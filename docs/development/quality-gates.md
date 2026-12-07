# Quality gates

Use this before large changes, reviews, commits, and pushes.

## One-time local setup

```bash
mise install     # Optional: pinned Node.js, pnpm, hk, pkl and cargo tools
pnpm bootstrap   # Install the git hooks and all dependencies
```

`pnpm bootstrap` runs `scripts/bootstrap.mjs`. The script uses only Node
built-ins, so it runs before any install. It checks for Node.js 22.13.0 or
later, pnpm and hk, and prints one install hint for each missing tool. It
removes a `core.hooksPath=.githooks` setting from the repository config of an
old clone, and warns about any other `core.hooksPath` value. Before git 2.54,
hk installs hook files that git ignores while `core.hooksPath` is set, so the
warning then tells you that the hk hooks do not run. Then it installs the hk hooks and runs
`pnpm install --frozen-lockfile` at the root and in `editors/vscode`. You can
run it again at any time.

### Git hooks with hk

[hk](https://hk.jdx.dev) runs the git hooks. The root `hk.pkl` defines the
`pre-commit`, `commit-msg` and `pre-push` hooks. hk evaluates `hk.pkl` with the
`pkl` CLI, so install both. `pnpm bootstrap` then runs `hk install --mise`
when mise is on `PATH`, and `hk install` when it is not.

Without mise, install `hk` and `pkl` at the versions in `mise.toml`.
`--mise` starts the hooks through `mise x`, so a shell or git
client without mise activation still finds hk. `HK=0 git commit` skips the
hooks for one command. `HK_SKIP_STEPS=<step> git commit` skips only the named
step, for example `HK_SKIP_STEPS=file-size`.

hk runs the steps of a hook in parallel. A pre-commit step with a `glob` runs
only when a staged file matches it, so a commit without Rust inputs skips
`cargo fmt`, Clippy, the Miri cfg check and the Miri file system test check.
hk does not match deleted files, so a commit that only deletes a Rust file
also skips them. The pre-push hook runs
`cargo fmt` and Clippy with no glob and catches that case. A rebase applies
resolved conflicts without the pre-commit hook, so the pre-push hook also runs
`npm run lint:js` and `npm run fmt:js:check` on every file in the JavaScript
scopes. Like `cargo fmt`, this step checks the working tree, not only the
pushed commits. The pre-commit hook only checks.
Run `hk fix` to apply the fix commands, for example `cargo fmt --all`. The
hooks use `stash = "none"`, because every worktree of this repository shares
one git stash stack.

Run one hook by hand with `hk run pre-commit` or `hk run pre-push`. Add
`--plan` to see which steps run and why.

### Pinned tools with mise (optional)

The root `mise.toml` pins the local tools that the hooks and quality gates
call: hk, pkl, Node.js, pnpm, `typos`, `cargo-fallow`, `cargo-deny`, `cargo-audit`,
`cargo-nextest`, `cargo-llvm-cov` and `cargo-insta`. With
[mise](https://mise.jdx.dev) installed, run `mise install` to get the pinned
set. mise downloads prebuilt binaries, so the install does not compile tools.

mise is optional. Without mise, install each tool by hand at the version in
`mise.toml`. When a hook does not find a tool, it prints one hint line with the
pinned version and skips that check. `rust-toolchain.toml` owns the Rust
version through rustup, so `mise.toml` does not pin Rust.

Where CI pins a tool version, `mise.toml` uses the same version.
`scripts/workflow-policy.test.mjs` fails when the CI Node.js version or a
`tool: name@version` pin changes and `mise.toml` does not follow. The test
does not check typos, cargo-deny and cargo-fallow, because their CI actions
fix the tool version in the action commit. A Dependabot action bump then does
not fail. Update those three versions by hand. The same test fails when the pnpm version
in `mise.toml` is not the lower bound of `engines.pnpm` in the root
`package.json`,
the `packageManager` of `editors/vscode`, or a `pnpm/action-setup` step in
`ci.yml`, `commitlint.yml` or `contributors.yml`.

### Package installs

The root tools and `editors/vscode` are two separate pnpm projects. Each has
its own `pnpm-workspace.yaml` and `pnpm-lock.yaml`. The root
`pnpm-workspace.yaml` sets a 7-day minimum release age, fails the install on
an unapproved dependency build script, and keeps the flat `node_modules`
layout (`nodeLinker: hoisted`) that tools under `tools/` resolve through.
`editors/vscode/pnpm-workspace.yaml` sets the same 7-day minimum release age.
pnpm 11 ignores pnpm keys in `.npmrc`, so `editors/vscode/.npmrc` holds only
npm settings.

The root `package.json` sets `engines.pnpm` to `^11.25.0`. pnpm stops with
`ERR_PNPM_UNSUPPORTED_ENGINE` when its version is older than 11.25.0 or is
not pnpm 11. `mise install` gives pnpm 11.25.0. The root does not use the other
two pin fields:

- `packageManager`: `pnpm/action-setup` rejects a `packageManager` that
  differs from its `version` input. The PGO and ecosystem jobs set up pnpm 12
  for their public fixtures.
- `devEngines.packageManager`: npm fails `npm run` when no entry names npm.
  An entry that names npm makes `actions/setup-node` turn on npm caching, and
  that step fails because the root has no npm lockfile. Corepack also ignores
  an array value, so Dependabot then updates the lockfile with pnpm 10.

Dependabot reads `engines.pnpm`, so it updates `pnpm-lock.yaml` with pnpm 11.

The root `.npmrc` disables npm dependency lifecycle scripts by default. Keep
`--ignore-scripts` explicit on CI installs, including installs with `--prefix`
that load another package's configuration. Run required native builds and
extension-host downloads through the existing explicit build and test commands.
Do not turn install scripts back on for the whole dependency tree.

A root-only `pnpm install` is enough for the type-aware CLI test targets. The
type-aware CLI tests launch the real sidecar from `tools/type-aware-sidecar/`.
Without a sidecar-local install, the sidecar resolves `typescript` from
ancestor `node_modules` directories. The root `package.json` lists
`typescript` as an exact devDependency at the version of the sidecar. The
`overrides` entry in the root `pnpm-workspace.yaml` pins the same version.
`tools/type-aware-sidecar/test/backend-preflight.test.mjs` fails when these
versions differ. The root Dependabot entry ignores `typescript`, so change
the three versions together by hand.

The sidecar-local install is still needed in these cases:

```bash
npm ci --prefix tools/type-aware-sidecar
```

- The sidecar bench (`npm run bench --prefix tools/type-aware-sidecar`)
  imports sidecar-local devDependencies that the root install does not
  provide.
- The sidecar's own `node --test` suite checks the experimental `tsrs`
  backend. `tsrs` is a sidecar-local devDependency, so that test fails after
  a root-only `pnpm install`. The other tests of the suite pass.
- When the resolvable `typescript` is missing or too old (for example the
  root install is absent or out of lockstep), the sidecar exits with code 2
  and a stderr message naming the resolved version, its location, and the
  install fix; that failure is a missing install, not a code defect.

CI installs the sidecar explicitly, so these tests pass there either way.

The mutation runner companion has its own install, because its suite runs
against Vitest 5 and Vitest 4 from `tools/mutation-runner/node_modules`:

```bash
npm ci --prefix tools/mutation-runner
node --test tools/mutation-runner/test/*.test.mjs
```

The `fallow-api` end-to-end mutation tests in
`crates/api/src/mutation/e2e_tests.rs` also use this install, and the bun-test
end-to-end test needs `bun` on PATH. Without a dependency, each affected test
prints a skip message and passes. Set `FALLOW_MUTATION_E2E_REQUIRED=1` to make
these tests fail instead. The `Check` CI job installs the runner and Bun and
sets this variable, so a broken install cannot pass in CI.

The bun-test suite needs `bun` on PATH. Without it, the suite prints a skip
message. Set `FALLOW_REQUIRE_BUN=1` to make the suite fail instead. The CI job
`mutation-runner-floor` sets it. That job reads the lowest Node.js and Bun
versions from `crates/api/mutation-runner-protocol.json`, installs those exact
versions, and runs the companion tests.

The coverage producer corpus pins four JavaScript coverage producers in a
package of its own, so the root `pnpm install` every contributor and every CI job
runs stays untouched:

```bash
npm ci --prefix tests/coverage-producer-corpus/producers \
  --no-audit --no-fund --ignore-scripts
```

That install is needed only to re-record the corpus
(`npm run refresh:coverage-producers`) or to compare the committed maps against
the pinned producers (`npm run check:coverage-producer-drift`). Do not add
`--omit=optional`: `oxc-coverage-instrument` ships its platform bindings as
optional dependencies, and its WASI fallback does not stand in for them.
Importing the package then throws `Cannot find native binding`, so recording
stops instead of recording something subtly different.

The conformance gate itself (`npm run check:coverage-producers`, part of
`verify:full` and of the CI `check` job) reads the committed maps and needs no
producer install. It does need the binary: it runs `target/debug/fallow` and
stops with `fallow binary not found at <path>` when that is missing, so build
it first with `cargo build -p fallow-cli --bin fallow`, or run any `cargo test`
target that already does. Both re-recording commands name the Node they run on
when it differs from the Node the corpus was recorded on. That line is
provenance, not a gate: the recorded maps are byte-identical on Node 22.21.1,
22.23.2, 24.18.0 and 26.7.0, and a real V8 change surfaces as a map difference
with a message that names the row.

## Local resolution invariant

Every checkout runs the dependency versions it pins. Node resolves a bare
specifier by walking ancestor directories until it finds a matching
`node_modules` entry, and `npm run` extends `PATH` the same way, so a checkout
nested inside another checkout (a git worktree placed inside the clone) borrows
the outer install whenever it has none of its own. The tools then run at
whatever version the outer checkout pinned, and the results do not describe the
branch under test.

Install into the checkout you are working in:

```bash
pnpm install
npm ci --prefix tools/type-aware-sidecar
npm ci --prefix crates/napi
pnpm --dir editors/vscode install
```

`verify:full` runs `npm --prefix crates/napi run build:debug`, whose `napi`
binary comes from that package's own devDependencies.

`verify:fast` and `verify:full` check the local installs that their gates need
before the first gate runs. When an install is missing or stale, the run stops
at once and lists every install with its fix command, so one run finds all of
them. The list is in `scripts/verify-repo.mjs`. Add an entry there when a gate
starts to need a new local install.

A `verify:full` result only describes the checkout it ran in once all four of
those installs happened there. A checkout that reuses another checkout's
`node_modules` reports on that other checkout's pinned versions, so a finding
appears or disappears for a reason the branch does not contain.

`target/debug/incremental` grows without bound when several checkouts build
against the same profile. Deleting that one directory is safe and costs a single
slower build; never delete `target/` itself.

`scripts/assert-local-resolution.mjs` enforces the invariant for the
entrypoints that load third-party modules. The JavaScript lint, format, and
commitlint commands run it in their main script bodies, so npm's
`--ignore-scripts` option cannot skip the guard. Contract generation runs its
extension dependency preflight before any Cargo schema generation. When the
guard fires it names the foreign path it resolved and the install command that
fixes it. Entrypoints that import only `node:` builtins cannot escape and need
no guard. The type-aware sidecar keeps its own preflight in
`tools/type-aware-sidecar/src/backend-preflight.mjs` because it also checks the
backend version.

## Canonical commands

Run the smallest useful scope first:

```bash
npm run verify:fast
npm run verify:full
```

The underlying repository checks include:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy -p fallow-cli --features test-sidecar-key,schema-emit --all-targets -- -D warnings
cargo test --workspace --lib --bins --tests --examples
cargo check --workspace --benches
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --document-private-items
```

Focused integration checks:

- `bash action/tests/run.sh` for GitHub Action changes.
- `bash ci/tests/run.sh` for GitLab CI changes.
- `pnpm --dir editors/vscode run lint` and relevant editor tests for VS Code
  changes.
- `npm run conformance:public-smoke` for changes that need public
  real-project evidence.
- `node scripts/compare-binaries.mjs --base <bin> --head <bin>` for
  extraction or analysis changes that must not change the output. See
  [No-change evidence](#no-change-evidence-for-extraction-and-analysis-changes).
- `cargo test -p fallow-cli --test drift -- --include-ignored` for changes to a finding that the
  CLI, MCP, and `fallow_api` all report. Build `fallow-mcp` first; see the
  [drift contract](drift-contract.md).
- `cargo test -p fallow-cli --lib architecture_boundaries` for Rust changes
  that add a `fallow_core::` call to an engine adapter, an `env!` macro, or a
  new cross-crate import. These source rules are tests of the CLI crate, so a
  test run of the changed crate does not run them.
- `sh scripts/linux-keychain-test.sh --docker` for changes to the credential
  store of `fallow cloud login`. In a Linux container, it runs the `0600`
  credentials file test without D-Bus and the Secret Service test with
  `gnome-keyring`. The `Linux keychain` CI job runs the same script.
- `npm run check:knowledge-architecture` for docs and routing changes.
- `npm run check:agent-adapters` for skill or adapter changes.
- `python3 scripts/check_telemetry_doc_sync.py` when telemetry agent-source
  guidance or a public companion contract changes.
- `node scripts/check-audit-schema-doc-sync.mjs` when audit or dead-code JSON
  envelope versions or the public audit example change.

- `npm run check:conformance-fixtures` for dead-code detection changes: it
  scores the committed fixtures under `tests/conformance/fixtures/` against
  their `expected.json`. Runs in `verify:fast`.
- `node --test scripts/workflow-policy.test.mjs` for workflow changes and for
  Rust files with Windows-only code: each such file must start a Windows CI
  job. Runs in `verify:fast`. It also checks each script that a workflow runs
  with `node <path>.mjs`, directly or through an `npm run` or `pnpm` package
  script. When the script has a main guard, its sibling `<name>.test.mjs` must
  start it with `process.execPath` and check that its work began.
  A guard that never matches makes the script exit with 0 and do nothing, and
  only a start test finds this.
- `npm run check:dupes-accuracy` for duplication changes: it re-runs the
  hand-written corpus in `tests/benchmark-corpus/` and exits non-zero below the
  committed floor in `results/accuracy-baseline.json`. Runs in `verify:full`.
  The floor is a regression tripwire, not a published accuracy claim.
- `npm run check:self-analysis` for detection changes: it runs the `--root`
  dogfood steps of the CI `Fallow Self Analysis` job (`dead-code`, `health`
  and `dupes` on `editors/vscode` and `npm/fallow`) with `cargo run`. It reads
  the steps from `.github/workflows/ci.yml`, so it runs the same commands as
  CI. A change that reports more findings fails this job and no other gate.
  Needs the `editors/vscode` install. Runs in `verify:full`.

Both companion parity checks look for a sibling of the main checkout. In a
linked Git worktree, the main checkout is the clone that owns the worktree.
`FALLOW_DOCS_DIR` and `FALLOW_SKILLS_DIR` override this lookup. CI sets these
paths explicitly, and a missing companion at an explicit path fails the check.

When a guessed companion path is absent, the check prints `skipped:` with the
path it tried. It still reports a missing expected document when the companion
checkout exists.

### Test temp directory

On Unix hosts, `cargo nextest run` gives each run its own `TMPDIR`. The setup
script `scripts/nextest-run-tmpdir.sh` creates the directory. It also removes
each run directory that has not changed for two hours, because nothing removes
a directory at the end of its run. `.config/nextest.toml` attaches the script
to the `default` profile, and the other profiles inherit it. The config needs
nextest 0.9.123 or later.

The reason is the audit base snapshot cache. Each `fallow audit` in the suite
leaves one cache entry in the temp directory, and each later audit probes all
entries. The fixture of a test is gone after the test, so its entry stays for
the 30-day age limit. In a shared temp directory, a local suite run then
spends most of its audit time on this probe. `cargo test` does not run the
setup script, so it keeps the shared temp directory.

On a long-lived host, the entries of earlier runs stay in the shared temp
directory until their age limit. To remove them once, run
`fallow audit-cache prune --max-age-days 0` from a repository. With age `0`,
the command removes the entries whose recorded owner directory is gone. Add
`--dry-run` to see the decisions first.

### Hostile home folder

A unit test must not read the home folder, the per-user config folders or the
`PATH` of the machine that runs it. A clean CI runner has none of the files
that a developer machine has, so such a test passes in CI and fails locally.
Production code reads these values through `fallow_process::HostPaths`, and
a test passes its own value. The [host path read check](#hook-parity) keeps
the reads in one place.

The CI `Check` jobs run the suite through `scripts/hostile-host.sh`. These
are Linux jobs. The script is a Bash script with POSIX shims and a POSIX home
layout, and it sets only the Unix variables (`HOME` and the `XDG_` folders).
On Windows, the per-user folders come from `APPDATA` and `LOCALAPPDATA`, which
the script does not set, so the Windows job would get no hostile folders. The
macOS suite runs only in release validation, and this script does not run
there. The script makes a home folder
that holds:

- a `~/.fallow/bin/fallow-cov` binary that fails, with a `.sig` file;
- a `~/.gitconfig` with a `core.hooksPath` whose `pre-commit` hook fails;
- a folder at the end of `PATH` with `fallow-cov` and `git` shims that fail.

It sets `HOME`, `XDG_CONFIG_HOME`, `XDG_DATA_HOME` and `XDG_CACHE_HOME` into
that folder and
keeps `CARGO_HOME` and `RUSTUP_HOME`. The shim folder is the last `PATH`
entry, so an installed `git` still runs. A test that reads the host instead
of its own `HostPaths` value then finds these files and fails in CI. Run the
same suite locally:

```bash
bash scripts/hostile-host.sh -- cargo nextest run --workspace --lib --bins --tests --examples
```

Without `--dir`, the script makes the folder in `$HOME/.cache` and removes it
when the command ends. The folder must be outside the system temp folder,
because the write guard allows writes there and the write-scope tests need a
home folder outside every allowed folder. A cargo
or nextest wrapper that reads its own config from `HOME`, for example a mise
shim, fails under the script. Put the real toolchain binaries first on `PATH`
for that run, for example `PATH="$HOME/.cargo/bin:$PATH"`.
`scripts/test-hostile-host.sh` checks the script itself. It runs in the
`CI runner script self-tests` step of the CI `Typos` job.

## CI placement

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
  `benchmarks/download-fixtures.mjs`, `.github/actions/setup-rust/**`,
  `.cargo/config.toml`, `release.yml`, `pgo-validate.yml`, `Cargo.toml`, or
  `rust-toolchain.toml` changes. It skips Dependabot Cargo branches. For
  `Cargo.toml`, it runs only when a `[profile.release]` or
  `[profile.release.package.*]` section changes. For `release.yml`, it runs
  only when the top-level `env` or the `pgo-profile` or `build` job changes.
  `scripts/pgo-validate-inputs.mjs` makes this decision and runs the
  comparison when it cannot read the diff. It
  compares a PGO build with a base build of the same pull request. A weekly
  run on `main` covers dependency changes.
- `Test GitHub Action`, when its own paths change.

On push to `main` only (each one also has `workflow_dispatch`):

- `Coverage`, with the coverage floor.
- `Cross-Architecture`.
- `Ecosystem CI`, when Rust sources or `tests/ecosystem/**` change. It is not
  a required check and its analysis step never fails, so it does not run on
  pull requests.
- `Fuzz Smoke`, which also runs every week.
- `Scorecard`.
- The Rust leg of `CodeQL`. Its analysis takes about 20 minutes, longer than
  `CI` on most pull requests. A pull request analyzes Rust only when it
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
`CACHE_VERSION` or `DUPES_CACHE_VERSION` (`crates/extract/src/cache/types.rs`)
or `GRAPH_CACHE_VERSION` (`crates/graph/src/cache/mod.rs`) and the pull
request has no `ci:perf` label. The benchmarks load and save these caches,
so a format change can change the time of each warm run. Add the label to
fix the failure. The label event starts a new run, and the job passes.

```bash
node scripts/check-perf-label.mjs --base origin/main --labels-json '[]'
```

`CI` uses no macOS runner. The `VS Code target host` job runs the Linux and
Windows legs. The darwin-x64 leg runs in `Release Validation`: every week, in
the release pre-flight, and in each release. The release `vscode-host-smoke`
job also loads the darwin-x64 extension before the publish jobs can start. On
busy days, the macOS queue held a `CI` run on `main` for up to two hours.

On a schedule only: `Branch Coverage`, `Ecosystem (Full)`, `Oracle Seeds`,
and `Release Validation`. `Branch Coverage` runs every week and with
`workflow_dispatch`. It runs `cargo llvm-cov --branch` on the pinned nightly of
`Fuzz Smoke`, because `--branch` needs a nightly compiler. It writes line and
branch coverage to the job summary. It has no floor and does not gate a
release.

`Oracle Seeds` runs every day and with `workflow_dispatch`. It runs the
ignored seed sweep of the cache model tests over a wide seed range. Pull
request CI runs the same tests with the fixed `PR_SEEDS` only. Each scheduled
run starts at a new seed number, so the sweep searches new sequences. A
failure writes the failing template and steps to the job summary, with the
seed range that runs them again. Add the sequence to `REGRESSIONS` in
`crates/engine/tests/integration/cache_model/sequences.rs` when you fix the
cause. The sweep does not gate a release.

A second job runs the seed sweep of the mutation result cache model in
`crates/api/src/mutation/cache_model`. Each of its steps runs the real Vitest
or `bun test` runner, so a step costs much more than an analysis run. Pull
request CI runs its regression sequences, two fixed seeds, and the read-set
tests in the `Test` job, which installs Node, Bun and the
`tools/mutation-runner` packages. The scheduled job runs 100 new seeds a day.

The same job runs the seed sweep of the reach selection differential in
`crates/api/src/mutation/cache_model/reach_differential.rs`. Each seed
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
  cargo test -p fallow-api --lib mutation::cache_model::reach_differential::reach_seed_sweep -- --ignored --exact
```

The scheduled job also runs 100 new seeds of the reach selection differential a day.

A third job runs the seed sweep of the permutation oracle in
`crates/cli/tests/integration/permutation`. The test build of the CLI has the
`permutation-hook` feature of `fallow-config`. With `FALLOW_PERMUTATION_SEED`
set, the hook permutes the files and config candidates of the parallel source
walk and the discovered workspace list. The oracle runs `dead-code`, `dupes`,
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
compares the output of `dead-code`, `dupes`, `health` and `audit` in each
format. It also saves a baseline in each form and applies it in the other
form. Pull request CI runs fixed seeds and the seam property tests, which feed
backslash and drive-root paths into the path key code. The scheduled job runs
40 new seeds a day.

A fifth job runs the seed sweep of the surface differential in
`crates/mcp/tests/integration/surface_differential`. The oracle generates a
monorepo and runs each surface on its real path: the `fallow` binary, the
`fallow-mcp` binary over stdio (typed route and CLI route), the `fallow-lsp`
binary over the Language Server Protocol, the `fallow_api` calls of the Node
bindings, and the built Node bindings when `FALLOW_SURFACE_NODE_ADDON` names
the `crates/napi` directory. It compares normalized facts, not wire formats:

- the dead-code findings with paths, lines, columns and finding ids, and the
  editor diagnostics at the same positions with the same ids;
- the clone groups and families in report order, on each scope that covers
  every file (`--changed-since`, an empty `--baseline`, and `audit`);
- each dependency and export trace against the report;
- the effect of `FALLOW_CACHE_DIR` and `FALLOW_CACHE_MAX_SIZE` on each
  surface.

Pull request CI runs three fixed project seeds without the Node bindings in
the `fallow-mcp` integration tests. The scheduled job builds the Node
bindings and runs 100 new project seeds a day.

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

### Oracle proof

An oracle is a test that compares two results that must agree, for example a
warm cache run and a `--no-cache` run. The cache model tests in
`crates/engine/tests/integration/cache_model` are an oracle. The result
cache model tests in `crates/api/src/mutation/cache_model`, the permutation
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

### Prose-only main scheduling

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

### Rust cache retention

`.github/actions/setup-rust` saves a Rust cache only on `main`, and pull
request jobs restore it. The repository cache limit is 30 GB. When the caches
pass the limit, GitHub evicts the oldest entries within hours. A cache that a
daily or weekly run saves is then gone before its next run, and it evicts the
caches that pull request jobs restore. On pull requests, a cache miss made
`Windows path and subprocess handling` about 4 minutes slower. Each workflow
without a push trigger therefore passes `save-if: 'false'`. `release.yml` keeps
its caches, because a re-run of a failed release job reuses them.
`release-validation.yml`
saves only for a release or a manual run on `main`, not for its weekly run.
`PGO Validate` does not cache its fixtures. `scripts/workflow-policy.test.mjs`
checks this rule.

The `Check` jobs use the `mbx` cache backend of `setup-rust`. `rust-cache`
does not save workspace crates, so every job compiled them again. mbx saves
them with their incremental state. In a pilot of five runs per case, the
restore and build of a `Check` job took a median of 112 s against 367 s with
no source change, and 181 s against 407 s after a change in `crates/graph`.
One mbx entry is about 4 GB, and each push to `main` saves a new one. The
`Prune Check cache` job keeps the newest entry of each runner image and
deletes the older ones after each push to `main`. The cache key names the
runner image, because a build script or proc macro that one image compiled
can fail to load on another.

### Parallel heavy jobs

The slowest `CI` jobs have parts that run in parallel:

- `Check (1/3)`, `Check (2/3)` and `Check (3/3)` each build every test binary
  and run a third of the nextest suite (`--partition hash:N/3`). The build
  takes about 3 minutes, and the suite uses about 48 CPU-minutes. With two
  partitions, the slowest `Check` job was the last job of most pull request
  runs. `Check (1/3)` also runs the coverage producer conformance check,
  `Check (2/3)` the runtime-coverage feature tests, and `Check (3/3)` the
  schema drift gate.
- `Lint and contracts` runs both Clippy passes, `cargo fmt --check`, the
  contract bundle drift gate and the staged subgenerator tests.
- `NAPI package` runs the NAPI build and smoke test. On `main` the build uses
  the `napi-release` profile and takes about 7 minutes, so it runs beside the
  lint steps and not after them.
- `Windows path and subprocess handling` runs the Windows nextest selection
  and the platform Clippy pass. `Windows drift harness` runs the drift harness
  on Windows. The two Windows jobs have the same trigger.
- `Miri` runs `cargo miri test` for `fallow-types`, `fallow-graph` and
  `fallow-extract` as parallel processes in one step. The Miri interpreter
  uses one core, so the job takes as long as the slowest process.
  `fallow-graph` runs as three shards with test name filters. The last shard
  skips every filter of the other two, so each test runs exactly once.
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
`Check (1/3)` and `Lint and contracts` may use the runner that the
`heavy-runner` selector step picks, because the Blacksmith credit model
reserves those two jobs. Each split job uses one more runner slot in a run. `scripts/workflow-policy.test.mjs` asserts that each moved step runs in
exactly one of these jobs.

### Rule for new workflows

A job that runs on pull requests must meet one of these conditions:

1. It is a required status check on `main`.
2. It catches a bug class that `main` cannot catch one commit later. An example
   is a comparison of the pull request with its base.

Put every other job on push to `main`, on a schedule, or behind the `ci:perf`
label. When you add a workflow that runs on push to `main`, or move a check
from pull requests to `main`, update `REQUIRED_WORKFLOWS` in
`scripts/verify-release-ci.mjs`.

### Release gate

A release must not start unless every check passed on the release commit.
The `release-context` job in `release.yml` runs
`scripts/verify-release-ci.mjs --sha "$GITHUB_SHA"` before anything builds or
publishes. The script reads the workflow runs for the release SHA and:

- requires a successful run of each workflow in `REQUIRED_WORKFLOWS`;
- requires every other push run on that SHA to end as success, skipped, or
  neutral;
- ignores pull request runs and the release workflows;
- uses the newest run per workflow, and the latest attempt of that run;
- waits while a run is queued or in progress, and polls every 60 s for up to
  150 min (`--timeout-minutes`).

Path filters can skip a required workflow on a release commit. Run the gate
locally with `--dispatch-missing` before the release dispatch. After the grace
period, the script starts each missing workflow once with
`gh workflow run <file> --ref main` and waits for it. It starts runs only while
`main` on GitHub is the release commit. Outside GitHub Actions, the token
defaults to `gh auth token` and `--repo` defaults to the `origin` remote.

The release procedure tells you how to fix a missing or failed run.

### CI metrics

`node scripts/ci-metrics.mjs` reads recent completed runs with `gh api`. It
prints the queue time, run time, and wall time as p50 and p90 per workflow and
per job, and the number of jobs per pull request run. Use `--limit`,
`--workflow`, `--event`, and `--json` to select and export the data. Measure
before and after a CI change.

### Optional bounded Blacksmith Miri trial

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

### Optional bounded Blacksmith heavy jobs

`Check` and Release Validation's `drift-full` use GitHub by default. Set the
repository variable `BLACKSMITH_HEAVY_ALLOCATION` only after confirming the
current monthly allowance, usage and organization headroom:

```json
{"month":"2026-09","budgetCredits":2280,"priorReservedCredits":2100,"allocations":[{"workflow":"ci.yml","job":"check","firstRunNumber":12345,"slots":1}]}
```

This example activates nothing. Each 4-vCPU Ubuntu 24.04 Check slot reserves
180 credits, because one slot gives the runner to two parallel 30-minute jobs:
`Check` and `Lint and contracts`. Each full drift slot reserves 210. Each job
costs its timeout at 2 credits per minute plus 30 credits for its own runner
start, checkout and cache overhead. A Check slot is 2 x (30 x 2 + 30) = 180,
and a drift slot is 90 x 2 + 30 = 210.

When a change raises a slot cost, update `BLACKSMITH_HEAVY_ALLOCATION` in the
same step. Otherwise the selector rejects the complete record, and every heavy
job falls back to GitHub-hosted runners, including the release `drift-full`
jobs.

For the change from 90 to 180 credits per Check slot, halve the `slots` of each
`ci.yml/check` window. The reservation in credits stays the same. Put the
`drift-full` windows first in `allocations`, because the selector reserves
credits in array order. The selector before this change also accepts the
migrated record, so set the variable before the merge.

The only supported pairs are `ci.yml/check`,
`release-validation.yml/drift-full` and `release.yml/drift-full`. Reusable
validation uses its caller's workflow identity and run number, so direct and
called release windows are separate. Every window must fit the shared budget,
including unmatched windows. Duplicate pairs, malformed fields, unsafe numbers,
expired months and budgets above 8,000 fail closed. Confirm larger allowances before use.

The heavy prior must cover the live same-month Miri variable's full cumulative
reservation. Invalid Miri accounting rejects heavy admission. Keep a manual
ledger of all earlier heavy and Miri windows when replacing either variable.
Reserve skipped and cancelled slots in full. Start replacement windows after
previous endpoints; never recycle slots or renew automatically. Earlier-month
Miri windows expire, but already-running work still needs manual accounting.
Avoid month-end admission when queue delay could cross billing months.

Selectors use trusted `main` code with read-only permissions. CI publishes
each selection as an output of `Detect changes`; Release Validation keeps its
own `heavy-runner` job. Missing variables
skip startup. Failed selection, unknown callers, forks, Dependabot and reruns
use GitHub while substantive validation still runs. Only CI main pushes or
internal PRs, direct main release dispatches or schedules, and Release main
dispatches are eligible. Reusable validation still checks the caller's SHA.
Verify actual runner placement and results before claiming an enabled trial or
a speed improvement. Reservations estimate cost; they do not enforce billing.

## Rust conventions

- Prefer early returns and guard clauses.
- Use `FxHashMap` and `FxHashSet`.
- Treat `unwrap` and `expect` on user-controlled paths as defects unless
  strongly justified.
- Give every lint suppression a reason.
- Preserve size assertions when touching hot-path types.
- Normalize path separators in tests.
- In a timing assertion, measure only the operation under test. Read the
  elapsed time before you wait for a killed descendant to exit. The init
  process must reap an orphan, some container init processes reap zombies
  only after seconds, and `kill -0` reports a zombie as live.
- Redact versions, durations, temporary roots, and other volatile data in
  snapshots.

## Cargo feature unification

The cargo-fallow rule `feature-unification-drift` compares the crate features
of `cargo build -p fallow-cli` with those of `cargo build --workspace`. Cargo
resolves features per build, so a feature that only another member enables
makes cargo compile two variants of that crate and its dependents. After each
edit, a switch between the two commands then compiles the fallow crates again.
Fix a failure with the feature in `[workspace.dependencies]`, or with a
feature-only dependency in `crates/cli/Cargo.toml`. `unify-features` in
`[workspace.metadata.fallow.deps]` names the member. The rule runs in each
`cargo fallow check` (see [Rust structure](#rust-structure)).

## Resolved run guards

The library tests of `fallow-cli` hold the guards of the resolved run. Run
them with `cargo test -p fallow-cli --lib -- cli_production`. Each guard
lists its allowed sites with an exact count, so a new site fails and a
removed site asks for a smaller count.

- `config_load_guard_tests.rs`: each CLI production call that loads a config
  or opens a session without a resolved run.
- `env_read_guard_tests.rs`: each production string literal, in every crate,
  that is the name of a run variable of `fallow_config::EnvVar`. Literals in
  macro bodies and attributes count. Doc comments and test code do not.
- `testing_feature_tests.rs`: no manifest turns on the `testing` feature
  outside `[dev-dependencies]`. A release build then has no session
  constructor that takes a config without a run.
- `runs_by_default_owner_tests.rs`: each production call of
  `DuplicatesConfig::runs_by_default` outside `fallow-config`. The plan of the
  run decides the duplication analysis; the health score is the one owner.
- `selection_key_guard_tests.rs`: each read of a selection key outside
  `fallow-config`.

## Hook parity

Codex does not execute `.claude/settings.json` hooks. Mirror the repository
hooks manually when they did not run.

Claude runs `node scripts/check-comment-quality.mjs --claude-pre-tool` before
each `Edit`, `Write`, and `MultiEdit`. The hook blocks an edit that adds a
narration comment or a comment about the edit history. Codex does not run
this hook, so run `node scripts/check-comment-quality.mjs --working-tree`
before you commit.

Pre-commit parity:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
typos
python3 scripts/scan-hidden-unicode.py --mode committed --staged
sh scripts/check-conflict-markers.sh --staged
node scripts/check-comment-quality.mjs --staged
cargo fallow boundaries --fail-on-issues --quiet
node scripts/check-miri-fs-tests.mjs
node scripts/check-host-reads.mjs
cargo fallow size --staged --fail-on-growth --quiet
sh scripts/hook-file-length.sh HEAD
sh scripts/hook-changelog-fragments.sh
npm run lint:js
npm run fmt:js:check
```

Write changelog entries to `changelog.d/<branch>.md`, never to `CHANGELOG.md`.

The JavaScript checks run only when staged files touch a lintable JavaScript or
TypeScript scope. `typos`, Python, and Node checks run only when the matching
tool is installed, exactly as in the `hk.pkl` pre-commit hook. When `typos` or Node
is missing, the hook prints a hint with the version in `mise.toml`. The Miri cfg check
runs only when staged files include a Rust file. The conflict-marker check fails
when a staged line starts with `<<<<<<<`, `|||||||` or `>>>>>>>`; build such
lines at runtime in tests. `cargo fmt` and Clippy run
only when staged files include a Rust file or a Cargo, toolchain, rustfmt or
Clippy config file. The file-size check runs only when staged files include a
`.rs` file. The file-length check runs only when staged files include a `.mjs`
or `.ts` file, `.fallowrc.json` or `scripts/fallow-file-length.json`. See
[File size](#file-size).

The Miri cfg check reads the crates that the CI `miri` job tests. It fails when
code that Miri compiles names a module declared under `not(miri)`, for example
a `#[cfg(test)]` module that calls `crate::tests::parse_ts` while `mod tests`
is `#[cfg(all(test, not(miri)))]`. The Miri job is path-filtered and slow, so
this check runs in `verify:fast`, in the pre-commit hook, and in the CI script
tests on every pull request. Fix a failure with `#[cfg(all(test, not(miri)))]`
on the calling module.

The Miri file system test check (`npm run check:miri-fs-tests`) reads the
same crates. It walks the modules that the Miri build compiles, from
`src/lib.rs` and each file in `tests/`. It fails when a `#[test]` function
calls `tempdir(`, `tempfile::`, `TempDir` or `std::fs::` and has no
`cfg_attr(miri, ignore ...)` mark. The message gives the attribute to add.
A test under `not(miri)` or with a plain `#[ignore]` passes. The check reads
only the body of the test. A file system call or a rayon pool start in a
function that a test calls needs a Miri run, as the `Miri` CI item describes.
The check runs in `verify:fast` and in the pre-commit hook.

The host path read check (`npm run check:host-reads`) reads every Rust file
under `crates/` and `fuzz/fuzz_targets/`. `fallow_process::HostPaths` in
`crates/process/src/host_paths.rs` is the one reader of the host paths. Read
them at a boundary with `HostPaths::from_env()` and pass the value to the
code that needs it. A unit test then builds its own `HostPaths` and does not
read the home folder or the tools of the machine.

The check fails on these forms when the key is `HOME`, `PATH`, `USERPROFILE`,
`APPDATA`, `LOCALAPPDATA` or an `XDG_` variable:

- `std::env::var` or `std::env::var_os`, also with a turbofish, or through a
  `use std::env::var_os as <name>` alias;
- `env!` and `option_env!`;
- a plain string key or a raw string key such as `r"HOME"`.

It also fails on `vars_os()`, `env::vars()` and a `home_dir(` call.

The check skips the owner, files in a `tests/` folder, and test-only code:
`#[cfg(test)]` modules, functions and impl blocks, and each file that a
parent declares with `mod <name>;` under a test `cfg`. A file name does not
make a file test-only. For example, `crates/cli/src/rule_pack/test.rs` is the
`fallow rule-pack test` command, and the check reads it.

A reviewed production read can carry a `// host-reads: allow: <reason>`
comment on the same line, or on a comment line directly above it. These forms
stay out of scope, because a text check cannot follow them:

- a key in a variable or a constant, such as `std::env::var_os(key)`;
- a key in an array that a loop reads;
- a key that `format!` or `concat!` builds.

The check runs in `verify:fast`, in the pre-commit hook, and in the CI
`JS Lint and Format` job.

Pre-push parity:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --document-private-items
sh scripts/hook-cargo-fallow.sh origin/main upstream/main
sh scripts/hook-file-length.sh origin/main upstream/main
```

The `cargo doc` step is the same command as the required `Documentation` CI
job. A broken intra-doc link passes fmt and clippy, so the hook catches it
before the push. With no change the step takes under 1 s.

The `cargo-fallow` step runs the command of the required `Rust Structure` CI
job. See [Rust structure](#rust-structure). Like the CI job, it passes
`--base` with the first base ref that exists, so it also enforces the
file-growth gate for `.rs` files. A rebase commits resolved conflicts without
the pre-commit hook, so this step sees a long file that the rebase made grow
before the push. When `cargo-fallow` is not installed, the hook
skips the step and prints a hint with the version in `mise.toml`.

Recommended full local verification before review:

```bash
cargo test --workspace --lib --bins --tests --examples
cargo check --workspace --benches
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --document-private-items
```

## File size

A source file over 2000 lines must not grow. Two checks hold this limit:

- `cargo fallow size` checks `.rs` files.
- `fallow audit` checks `.mjs` and `.ts` files with `health.maxFileLines`.

### Rust files

The `file-size` pre-commit step runs `cargo fallow size --staged
--fail-on-growth` on each staged `.rs` file. The limit is 2000 lines
(`max-file-lines` in `[workspace.metadata.fallow.size]` of the root
`Cargo.toml`). The step fails in
these cases:

- A staged file over the limit has more lines than its `HEAD` version.
- A new staged file is over the limit.

A file over the limit can keep its size or shrink. The step reads the staged
blob, not the working tree, so unstaged edits do not change the result. A
renamed file is compared with its old path. The rule is no-growth only. It
does not ask a change to shrink a file.

The step skips these files:

- Generated files. One of the first 10 lines of a generated file is a
  comment with one of the exact headers that the repository generators
  write: `AUTOGENERATED FILE. DO NOT EDIT.`, or `Generated from <source>. Do
  not edit.` (`Generated by` is also valid). cargo-fallow also accepts an
  `@generated` comment. An author can still add a header by hand, so review a
  new generator header like any other change.
- Files in a `snapshots` or `__snapshots__` directory. Snapshot files
  (`.snap`) are not checked file types.
- Test files. These are files in a `tests` or `test` directory, and files
  named `tests.rs`, `*_tests.rs` or `*_test.rs`. A test file grows with each
  new test case.

To fix a failure, move the new code to a new module, or remove lines from
the file in the same change. To skip only this step for one commit, run
`HK_SKIP_STEPS=file-size git commit`. `HK=0 git commit` skips all hooks.

The `Static checks` step of the CI `Rust Structure` job runs the same rule
on pull requests, with `base: auto`. It compares `HEAD` with the merge base
of the pull request base branch:

```bash
cargo fallow size --base origin/main --fail-on-growth
```

Every pull request that changes Rust inputs runs this gate. A pull request
that must grow a large file needs a maintainer decision. The step runs after
a failed input detector. When the step cannot read the base ref, for example
because the ref is not fetched, it exits with 2, not 1.

## Rust structure

[cargo-fallow](https://github.com/fallow-rs/cargo-fallow) checks the Rust
workspace. The configuration is in `[workspace.metadata.fallow]` of the root
`Cargo.toml`. The required `Rust Structure` CI job, the `cargo-fallow`
pre-push step and `npm run verify:fast` run the same command:

```bash
cargo fallow check --baseline cargo-fallow-baseline.json --fail-on-issues
```

The CI job and the pre-push step also pass `--base` with the base branch, so
they enforce the file-growth gate. `npm run verify:fast` checks file growth
in its separate `Large file growth` step.

The required CI job stays present on every pull request. Its
`scripts/rust-structure-inputs.mjs` detector reads the complete merge-base
diff, including deleted paths and both sides of renames. Analysis can skip
only when every change is known prose (`docs/**/*.md`, `changelog.d/*.md`
and the root contributor documents listed in the script), or JavaScript,
TypeScript, CSS or HTML source under `npm/`, `editors/`, `tools/viz-frontend/`,
`tools/`, `examples/` or `benchmarks/`.

All other paths run analysis, including Rust source anywhere, crate and fuzz
workspaces, manifests and locks, Cargo configuration, the baseline, toolchain,
workflow and detector changes. Empty diffs, missing commits, mismatched
checkouts, unknown change statuses and failed detection also run analysis.
Every push to `main`, including release commits, runs analysis. Local gates
always run the full command. CI requests JSON output to avoid the action's
additional human-output analysis pass. With `sarif-output: when-needed`,
a clean check also skips unused SARIF generation. Findings, warnings and
failures retain SARIF diagnostics.

Each gate fails the run:

- `deps`: a dependency that no code uses, or that only tests use. A
  feature-only dependency goes in `ignored` of
  `[package.metadata.fallow.deps]`, with the reason.
- `files`: a `.rs` file that no target compiles.
- `visibility`: a `pub`, `pub(crate)` or `pub(super)` item that can be less
  visible. `production` lists the release binaries. `public-crates` lists
  the libraries that other repositories read, and their exported items are
  entry points. Each other library gets each rule, also when crates.io
  publishes it. Run
  `cargo fallow fix --dry-run`, then `cargo fallow fix --yes`, then the
  Clippy commands. Clippy can reject an edit that `fix` accepts.
- `boundaries`: the rules in `[workspace.metadata.fallow.boundaries]`.
  - The crate rules keep the dependency direction of
    [Architecture invariants](../architecture-invariants.md).
  - The source rules keep the semantic client in `fallow-api` and the
    process-tree code in `fallow-process`. A source rule matches tokens, so a
    pattern in a comment or a string does not match.
  - `parse-through-parse-bounded` lists each file with production parser
    calls and the count. A new call needs `parse_bounded` and a higher `max`.
    An entry with fewer calls than `max` fails, so the list stays exact. An
    entry with `require = ["parse_bounded("]` must also call `parse_bounded`.
  - cargo-fallow counts the uses in the `fuzz/` workspace, so an item that a
    fuzz target calls keeps its `pub`.
  - `explicit-type-reexports` rejects a glob re-export of the internal type
    modules from `fallow-engine` and `fallow-api`.
  - `miri-build-compiles` finds a path from `cfg(test)` code to an item that
    the Miri build does not compile, for example a `not(miri)` test module.
- `complexity`: a function over the cognitive limit of 25 or the cyclomatic
  limit of 20. With `cyclomatic-policy = "flat-match"`, a `match` with no
  guard and no decision in an arm counts as one decision.
  `cargo-fallow-baseline.json` holds the functions that were over
  a limit when the gate started. A new function over a limit fails. When you
  simplify a function in the baseline, save the baseline again with
  `cargo fallow check --only complexity --save-baseline cargo-fallow-baseline.json`.
- `dupes`: the duplication percentage of production code over `threshold`
  in `[workspace.metadata.fallow.dupes]`. `production = true` leaves test
  code out, so test duplication cannot hide a rise in production code. The
  threshold is a ratchet just above the current percentage, so a change that
  adds a clone can fail the gate. Remove the clone, or remove another clone in
  the same change. The `code-duplication` rule is `off`, so the report has no
  clone group. To list the groups, set the rule to `warn` for one local run
of `cargo fallow dupes`. Lower
  `threshold` when the percentage goes down.
- `parse`: a target root file that does not parse.

The cargo-fallow complexity model is not the Clippy model, so a function can
pass `clippy::cognitive_complexity` and fail the cargo-fallow limit.

To hide one finding, put `// fallow-ignore-next-line <rule> -- <reason>`
above the line. Link the cargo-fallow issue when the finding is a cargo-fallow
false positive. `cargo fallow explain <rule>` explains each rule.


### JavaScript and TypeScript files

The first `health.thresholdOverrides` entry in
`scripts/fallow-file-length.json` sets
`maxFileLines: 2000` for `**/*.mjs` and `**/*.ts`. Two later entries set
`maxFileLines: 0` for test files and for generated files, so the check skips
them. A later entry wins. Add a new generated `.mjs` or `.ts` file to the last
entry. The check also skips each path in `ignorePatterns` and in
`health.ignore`.

`scripts/fallow-file-length.json` extends `.fallowrc.json` for the gate. The
overrides are not in `.fallowrc.json`, because there they change each
`fallow health` run in the repository. The gate config also
turns off the cyclomatic, cognitive and CRAP rules, and it sets
`audit.worsened` to `error`. A change then fails only on file length. The
audit fails in these cases:

- A new file is over the limit, or a file crosses the limit (`introduced`).
- A file over the limit grew by 5 lines or more (`worsened`).

A file over the limit that grew by 1 to 4 lines stays `inherited` and passes.
This is the line-count tolerance of `fallow audit`. A comment line and a blank
line count as lines.

`scripts/hook-file-length.sh` runs the audit. It uses
`target/debug/fallow` when it exists, else a `fallow` on the `PATH`. When it
finds no binary or no base ref, it prints a note and passes, because CI still
runs the check:

```bash
fallow audit --config scripts/fallow-file-length.json --base <merge-base> --no-css --quiet
```

The script gives the merge base of `HEAD` and the ref to `--base`, not the
ref. `fallow audit` reads the base files at the commit that `--base` names.
When the base branch removed lines from a long file after the branch started,
a compare with the ref shows growth that the branch did not add.

- The `file-length` pre-commit step compares the working tree with `HEAD`.
  It reads the working tree, not the staged blob.
- The `file-length` pre-push step compares the working tree with the merge
  base of `origin/main`, or of `upstream/main` in a fork clone.
- `npm run verify:fast` runs the script against `origin/main`.
- The `File length` step of the CI `Fallow Self Analysis` job runs the audit
  with the binary of the pull request against `HEAD^1`. HEAD is the merge
  commit of the pull request, so `HEAD^1` is the tip of the base branch. The
  job runs when a pull request changes a `.mjs` or `.ts` file or one of the
  two config files.

To fix a failure, move the new code to a new module, or remove lines from the
file in the same change. To skip only the hook step for one commit, run
`HK_SKIP_STEPS=file-length git commit`. The CI step has no skip route.

`verify:fast` runs the two checks as its `Large file growth` and `File length`
steps, so a local run finds the failure before CI does. The steps compare with
the local `origin/main` ref, so run `git fetch origin main` first to compare
with the current base. When `origin/main` does not exist, for example in a
fork clone with another remote name, `verify:fast` skips the steps and prints
the reason.

`Large file growth` compares only commits. The `Staged file growth` step of
`verify:fast` runs the rule of the pre-commit hook on the staged files, so
stage the change before you run `verify:fast` to find growth before the
commit. No step checks unstaged changes.

During a merge commit, the pre-commit step compares each file with the larger
of its `HEAD` and `MERGE_HEAD` versions. Thus growth that the merged branch
brought in does not fail the merge. On `git commit --amend`, the step compares
with the commit that the amend replaces, so it does not see growth that is
already in that commit. The CI step is the authoritative check for amends.

## Version bumps

The `Version bumps against the base` step of the CI `JS Lint and Format` job
checks each `*CACHE_VERSION` and `*SCHEMA_VERSION` constant in the Rust
sources. The step reads the net change that the non-merge commits of the
pull request make to each constant. It fails when the pull request head has
the same value as the current base branch for such a constant. A merge of
the base into the branch moves the merge base, so the step does not use the
merge base. A removal and a bump that the branch reverts again do not count.

This case occurs when two pull requests make the same bump, for example
`CACHE_VERSION` from 372 to 373. Git merges two equal edits with no conflict,
so the second merge keeps 373. A warm cache of the old format then matches
the new version. To fix a failure, set the constant above the value on the
base branch.

```bash
node scripts/check-version-bumps.mjs --base origin/main
```

The step compares the pull request head, not the merge commit of the
checkout. The required checks do not require an up-to-date branch, so a
green run can become stale when the base branch moves. A rebase that is not
`scripts/ship-rebase.mjs` can drop an equal bump from the commit, and then
the step cannot see the bump. `scripts/ship-rebase.mjs` compares the values
before and after each rebase of the serial merge flow. With `--if-needed`,
it also compares the values of a squash merge without a rebase, and it
rebases when that merge loses a bump. Both scripts use
`scripts/version-constants.mjs`.

These checks see a bump, but they cannot see a missing one. The graph cache
key has no binary version, so a change to how the graph is built must bump
`GRAPH_CACHE_VERSION`, or a warm run replays the old graph. The
`cache::source_pin` test in `crates/graph` parses each production module of
the crate and pins a hash of its tokens to the version. When that code
changes, the test fails. Bump the version when the persisted graph can hold
other facts, then set the pin to the values that the failure prints. Comments,
formatting and code that compiles only with `test` do not change the hash. The
pin covers only `fallow-graph`. A change in a crate that feeds the graph, such
as the extraction or the plugin config code, still needs a decision without a
test.

## Evidence standard

For a bug fix, prove the reproduction fails without the change, passes with the
change, and works on a public real project or representative public fixture.
Then run the relevant broad suite.

Each claim in a pull request or review states how far its proof goes:

1. stated: the claim has no evidence yet;
2. pointed at: a source line supports it;
3. shown impossible: the types or the control flow exclude the other case;
4. ran: a command produced the expected output;
5. reproduced: the behavior shows on a real project or public fixture.

A safety claim needs level 4 or 5. When a check fails or passes too easily,
suspect the check first: confirm that the binary under test contains the change
and that the cache (`.fallow/`) does not serve an older result.

Do not call a local failure or warning pre-existing or a flake, and do not
skip a hook for it, until you prove it on `origin/main`. Run the same command
in a clean worktree of `origin/main`, without the `.fallow/` cache of your
branch. When it does not fail the same way there, treat the failure as caused
by the change. For a failed CI run, use the `also on main` result of the
`ship` monitor script.

### Test evidence

- Proof is not a permanent test. Record fix proof in the pull request test
  plan: a repro command, a temporary test, a fixture run, or before/after
  output. Delete a temporary proof test before you commit unless it clears the
  keep bar below. Zero new tests is valid for a narrow fix (`Tests kept: none`).
- Apply the keep bar. Commit a new permanent test (or table row) only when both
  hold:
  1. It catches a realistic regression that the compiler, Clippy, schemas, and
     existing tests miss.
  2. Normal users would hit the bug, or the test guards a high-consequence area:
     - analysis accuracy;
     - parser or graph invariants;
     - public output contracts;
     - security, license, or autofix safety;
     - cache invalidation or architecture boundaries.
- Do not write tests in these categories:
  - guarantees from types or derives (`Default`, `Clone`, `Debug`, `PartialEq`,
    plain serde roundtrips);
  - trivial getters and smoke runs without behavioral assertions;
  - cosmetic prose wording and rare edge cases with harmless fallback behavior;
  - wall-clock sleep timers;
  - redundant twins that hit the same branch as a surviving test.
- Test at one layer: the lowest layer that catches the regression. Do not add a
  CLI subprocess integration test when a unit test in the owning crate already
  covers the branch. Keep one representative CLI integration test per command
  contract, flag surface, or exit code.
- Before you add a test, search for a test that already covers the behavior.
  Extend that test. Do not add a new test or standalone test file with the same
  setup and the same assertion.
- Do not add one test for each flag alias or spelling when one shared code
  path handles them. Test that path once, in the module that owns it. The
  checks per surface and alias that
  [`drift-contract.md`](drift-contract.md) requires stay.
- Write the expected value by hand. A test that computes its expected value
  with the code under test proves nothing.
- Give every "no finding" assertion a positive control: a second input on
  which the same rule does report. Without it, a detector that reports nothing
  also passes.
- Read every snapshot diff before you accept it.
- Fix the pattern, not the instance. Search for the other places where the
  same defect shape occurs and cover them in the same change.
- When a test waits for a child process, wait for a readiness signal. Stop
  early when the worker thread or process ends. Use a wall-clock bound only to
  prevent a hang.
- Put a timing assertion far below the duration of the failure case, not just
  above the normal duration. For example, use 20 seconds when a regression
  blocks for 30 seconds.
- To reproduce a timing flake, run the test binary at `nice -n 19` while busy
  loops such as `yes > /dev/null` fill every core.
- A test that removes write permission from a directory to force an error does
  not fail as expected when it runs as root, because root ignores the mode. Do
  not treat these failures as regressions. Run the tests as a normal user.

### Behavior comparison on public projects

When runtime behavior changes, run `npm run conformance:public-smoke` twice:
once with `--fallow-bin` set to the branch build and once with a release
build of the merge base (`git merge-base origin/main HEAD`), each with its
own `--out-dir`. Do not use the latest released binary as the baseline when
`main` has unreleased runtime changes: the diff then mixes those changes
with the changes of the branch. Pass `--clone` with a shared
`--cache-dir`: without a local project path, every project is skipped and the
script exits 2. Explain every difference in the pull request. An unexplained
difference is a finding.

### No-change evidence for extraction and analysis changes

Use `scripts/compare-binaries.mjs` to prove that a change to extraction or
analysis does not change the output on real projects. Build a release binary
of the merge base and a release binary of the branch. Then run:

```bash
node scripts/compare-binaries.mjs --base /path/to/base/fallow --head target/release/fallow
```

The script runs both binaries with `--format json --quiet --no-cache` on each
project and command, with `FALLOW_SUGGESTIONS=off`. The next steps read local
state, such as the Impact history, so they can differ between two runs. The
comparison therefore does not cover the next steps. The
script removes volatile keys, such as timings and run IDs, and compares the
results. Each pair gives one line: `IDENTICAL`, `DIFF` or
`ERROR`, the two exit codes, and the user CPU time of each run. The script
writes the normalized output and a unified diff of each `DIFF` to
`target/compare-binaries`. It exits 1 on a `DIFF`, an `ERROR` or an exit-code
mismatch.

The default projects are `fastify`, `vue-core`, `svelte` and `next.js` under
`benchmarks/fixtures/real-world/`. Run `node benchmarks/download-fixtures.mjs`
to get them. In a worktree, the script uses the fixtures of the main checkout.

The command set must cover every analysis that reads the changed facts. Bare
`fallow` does not run opt-in analyses such as `security`. The default set is
bare `fallow`, `security`, `health` and `dupes`. When a change touches facts
that other commands read, add each command with `--command`, for example
`--command flags` or `--command "dupes --mode semantic"`.

For documentation and agent discovery, validate a clean Git-visible tree,
classified root and maintainer documents, local links, repository source paths,
portable references, adapter drift, cross-repository contracts, the docs index,
and the Trigger Tree static gate.
