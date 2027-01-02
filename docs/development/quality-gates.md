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
step, for example `HK_SKIP_STEPS=file-size`. The [gate ledger](#gate-ledger)
records the result of each step and each skip.

hk runs the steps of a hook in parallel. A pre-commit step with a `glob` runs
only when a staged file matches it, so a commit without Rust inputs skips
the Rust format check and the Miri file system test check.
hk does not match deleted files, so a commit that only deletes a Rust file
also skips them. The pre-push hook reads the deleted files too and catches that
case. Clippy can take minutes, and the `cargo fallow` boundary rules read the
whole workspace. So both run in the pre-push hook and in CI, and not in the
pre-commit hook. A rebase applies
resolved conflicts without the pre-commit hook, so the pre-push hook also runs
`npm run lint:js` and `npm run fmt:js:check` on every file in the JavaScript
scopes. Like `cargo fmt`, this step checks the working tree, not only the
pushed commits. The pre-commit hook only checks.
Run `hk run pre-commit --fix` to apply the fix commands, for example
`cargo fmt --all`. The hooks use `stash = "none"`, because every worktree of
this repository shares one git stash stack.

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
does not check typos and cargo-fallow because their CI actions fix the tool
version in the action commit. Update those two versions by hand when the
actions change. CI installs cargo-deny and cargo-audit without specifying a
version, so their local pins are independent.

The same test fails when the pnpm version in `mise.toml` is not the lower
bound of `engines.pnpm` in the root `package.json`, the `packageManager` of
`editors/vscode`, or a `pnpm/action-setup` step in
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

The `fallow-mutation-runner` end-to-end mutation tests in
`crates/mutation-runner/src/mutation/e2e_tests.rs` also use this install, and the bun-test
end-to-end test needs `bun` on PATH. Without a dependency, each affected test
prints a skip message and passes. Set `FALLOW_MUTATION_E2E_REQUIRED=1` to make
these tests fail instead. The `Check` CI job installs the runner and Bun and
sets this variable, so a broken install cannot pass in CI.

The bun-test suite needs `bun` on PATH. Without it, the suite prints a skip
message. Set `FALLOW_REQUIRE_BUN=1` to make the suite fail instead. The CI job
`mutation-runner-floor` sets it. That job reads the lowest Node.js and Bun
versions from `crates/mutation-runner/mutation-runner-protocol.json`, installs those exact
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

While you build a change, run the Rust tests that the change can affect:

```bash
npm run test:affected
```

The script compares the branch with the merge base of `origin/main`. It
includes the working tree and the untracked files. The selection follows
these rules:

- A change only in workspace packages tests those packages. It also tests
  each package that depends on them.
- A change to a file outside the packages tests the whole workspace. Rust
  tests read fixtures, docs, schemas and scripts from the repository root.
- The nextest `local` profile in `.config/nextest.toml` leaves out the
  slowest tests. They take about 42% of the test time in CI.

Use `--slow` to include the slow tests and `--all` to test the whole
workspace. Use `--dry-run` to see the selection. The selection is an
estimate, so CI still runs every test on each pull request.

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
- `cargo test -p fallow-cli -p fallow-mcp -p fallow-lsp --test drift -- --include-ignored` for changes to a finding that the
  CLI, MCP, and `fallow_engine::programmatic` all report. Build `fallow-mcp` first; see the
  [drift contract](drift-contract.md).
- `cargo test -p fallow-cli --lib architecture_boundaries` for Rust changes
  that add a `fallow_core::` call to `crates/engine/src/core_backend.rs`, a git
  call to the CLI, or a workspace crate. These checks are tests of the CLI
  crate, so a test run of the changed crate does not run them.
- `cargo fallow boundaries --fail-on-issues` for Rust changes that add a
  cross-crate import or move code between modules.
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
- `npm run check:duplication-accuracy` for duplication changes: it re-runs the
  hand-written corpus in `tests/benchmark-corpus/` and exits non-zero below the
  committed floor in `results/accuracy-baseline.json`. Runs in `verify:full`.
  The floor is a regression tripwire, not a published accuracy claim.
- `npm run check:self-analysis` for detection changes: it runs the `--root`
  dogfood steps of the CI `Fallow Self Analysis` job (`dead-code`, `health`
  and `duplication` on `editors/vscode` and `npm/fallow`) with `cargo run`. It reads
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
`fallow config cache prune --max-age-days 0` from a repository. With age `0`,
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

[CI placement](ci-placement.md) says where each check runs, why, and the rule
for a new workflow. Read it when you add or move a workflow or a job.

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
  `DuplicationConfig::runs_by_default` outside `fallow-config`. The plan of the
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
node scripts/hook-cargo-fmt.mjs
sh scripts/hook-typos.sh
python3 scripts/scan-hidden-unicode.py --mode committed --staged
sh scripts/check-conflict-markers.sh --staged
node scripts/check-comment-quality.mjs --staged
node scripts/check-miri-fs-tests.mjs
node scripts/check-windows-path-filter.mjs
node scripts/check-host-reads.mjs
node scripts/check-tsconfig-reads.mjs
node scripts/hook-file-size.mjs
sh scripts/hook-file-length.sh HEAD
sh scripts/hook-changelog-fragments.sh
npm run lint:js
npm run fmt:js:check
```

Write changelog entries to `changelog.d/<branch>.md`, never to `CHANGELOG.md`.

The JavaScript checks run only when staged files touch a lintable JavaScript or
TypeScript scope. `typos`, Python, and Node checks run only when the matching
tool is installed, exactly as in the `hk.pkl` pre-commit hook. When `typos` or Node
is missing, the hook prints a hint with the version in `mise.toml`. The
conflict-marker check fails when a staged line starts with `<<<<<<<`, `|||||||`
or `>>>>>>>`; build such lines at runtime in tests. The Rust format check runs
only when staged files include a Rust file or a Cargo, toolchain, rustfmt or
Clippy config file. The file-size check runs only when staged files include a
`.rs` file. The file-length check runs only when staged files include a `.mjs`
or `.ts` file, `.fallowrc.json` or `scripts/fallow-file-length.json`. See
[File size](#file-size).

### Staged content

Three pre-commit steps read only the staged files, because the same check of
the whole repository takes seconds:

| Step | Pre-commit hook | Whole repository |
| --- | --- | --- |
| `cargo-fmt` | `rustfmt` on each staged `.rs` file | `cargo fmt --all -- --check` in the pre-push hook and in the required `Lint and contracts` CI job |
| `typos` | `typos` on the staged files | the required `Typos` CI job |
| `file-size` | `cargo fallow size`, only for a long file that grew | `cargo fallow check --base` in the pre-push hook and in the required `Rust Structure` CI job |

The steps read the index, so an edit that is not staged does not hide a problem
in the staged content. When a staged file can change the result of other files,
the step also checks the whole working tree:

- `scripts/hook-cargo-fmt.mjs` also runs `cargo fmt --all -- --check` when a
  `Cargo.toml`, rustfmt config, toolchain file or Cargo config file is staged.
- `scripts/hook-typos.sh` also runs `typos` on every file when the typos config,
  a `.gitignore` or `mise.toml` is staged.

The tools read their other settings from the working tree: `rustfmt` its config,
and `cargo fallow size` the line limit.

`git commit -a` and `git commit <path>` give the hook a temporary index.
cargo-fallow does not read that index
([cargo-fallow#412](https://github.com/fallow-rs/cargo-fallow/issues/412)), so
the `file-size` step does not find growth in such a commit. The pre-push hook
and CI find it.

`rustfmt` checks each staged `.rs` file, also a file that no crate includes as
a module. `cargo fmt --all` does not read such a file.

### Source checks

The Miri cfg rule `miri-build-compiles` reads the crates that the CI `miri` job
tests. It fails when code that Miri compiles names a module declared under `not(miri)`, for example
a `#[cfg(test)]` module that calls `crate::tests::parse_ts` while `mod tests`
is `#[cfg(all(test, not(miri)))]`. The Miri job is path-filtered and slow, so
the rule is part of `cargo fallow check`. That command runs in `verify:fast`,
in the pre-push hook, and in the required `Rust Structure` CI job. Fix a failure with `#[cfg(all(test, not(miri)))]`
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

The Windows path filter check (`npm run check:windows-path-filter`) reads the
staged files, or every file under `crates/` when `ci.yml` is staged. It fails
when a Rust file has Windows-specific code and no entry in the `windows-rust`
or `windows-type-aware` path filter of `ci.yml`. It also fails when the
`windows-clippy` step does not lint the crate of that file, and when a filter
entry names a file that does not exist. The message gives the entry to add. The
workflow policy test uses the same rules for every file in CI and in
`verify:fast`.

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
`fallow config rule-pack test` command, and the check reads it.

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
sh scripts/hook-cargo-fallow.sh origin/main upstream/main
sh scripts/hook-file-length.sh origin/main upstream/main
npm run lint:js
npm run fmt:js:check
```

The hook does not run `cargo doc`. The required `Documentation` CI job and
`npm run verify:full` run it. A broken intra-doc link passes `cargo fmt` and
Clippy, so run `cargo doc` by hand after a change of a doc comment.

`scripts/hook-rust-push.mjs` runs the three Rust steps: `cargo-fmt`,
`cargo-clippy` and `cargo-fallow`. It skips a step in two cases, and prints one
line with the reason:

- No pushed commit changes a Rust input against its merge base with the first
  of `origin/main` and `upstream/main` that exists. The Rust inputs are the
  `rust` path filter of `ci.yml`, the `rustInputs` list of `hk.pkl`, and the
  extra list in `scripts/lib/rust-inputs.mjs`. The pushed commit gives the
  first two lists. A release tag on a commit of `main` is one example, and a push
  that only deletes a branch is another. During a release, the GitHub Release
  must follow the tag without a long local build.
- The same command passed before with the same inputs. See
  [Reused passes](#reused-passes).

The script runs the step when it cannot prove one of these cases, for example
when no base ref exists. `hk run pre-push` gives no pushed commit, so it runs
each step. A push with another commit than `HEAD` reuses no pass, because the
steps check the tree of `HEAD`.

### Reused passes

`npm run verify:fast` and each push record a pass of `cargo-fmt`,
`cargo-clippy` and `cargo-fallow`. The next push reuses it only when all of
these inputs are the same:

- the tree of `HEAD`, with no uncommitted and no untracked file;
- the command and the merge base with the first of `origin/main` and
  `upstream/main` that exists;
- the versions of `rustc`, `cargo`, rustfmt, Clippy and `cargo-fallow`;
- the Cargo config files of the repository, its parent folders and the Cargo
  home folder;
- the environment variables of Cargo, rustc, the C compiler and fallow, for
  example `RUSTFLAGS`.

A new commit message keeps the tree, so the push after an amended message
reuses the pass. Run `verify:fast` after the commit: a run with uncommitted
changes records no pass. `verify:fast` itself always runs its gates.

The script records no pass when a tracked file changed during the run, also
when somebody reverted that change. It reuses no pass when a file has the
`assume-unchanged` or `skip-worktree` flag, when git ignores a tool config or a
file in `crates/` that a gate can read, when no base ref exists, when `CLIPPY_CONF_DIR` is set, when a
tool of the list is missing, or when a Cargo config file names other files with
`include`, `paths` or `patch`.

The passes are in the `gate-passes` folder of the git folder of the worktree.
Delete that folder to run every step again.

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

## Gate ledger

`scripts/gate-ledger.mjs` prints one line per gate for a time window. The
line shows how often the gate failed and what the next run of the gate did.
Use it to find a gate that catches problems, a gate that is noise, and a
gate that people skip.

```bash
node scripts/gate-ledger.mjs                                       # last 30 days
node scripts/gate-ledger.mjs --since 2026-11-28 --until 2026-12-27 # both days included
node scripts/gate-ledger.mjs --only local                          # no GitHub requests
node scripts/gate-ledger.mjs --only ci --min 5 --json
```

| Column | Meaning |
| --- | --- |
| `fired` | The gate failed. In CI, only the first attempt of a run counts. |
| `fixed` | The next complete run on a new commit passed the gate. |
| `flaky` | The gate passed on the same commit, with no change. |
| `again` | The next complete run failed the gate again. |
| `open` | The window has no later complete run. |
| `runs` | Local gates only: the runs that passed or failed. |
| `skipped` | Local gates only: a command carried a skip flag for the gate. |

`fired` is the sum of `fixed`, `flaky`, `again` and `open`. The local half
lists each gate that ran, also when it never fired. The CI half reads only
failed jobs, so a CI gate that is not in the table did not fail.

### CI half

The CI half reads the runs of `ci.yml` through `gh`. A gate is a job and its
first failed step, without the shard number. Pull requests and pushes to
`main` have separate tables. A later run that does not start the job, for
example because of a path filter, counts as `fixed`.

The script caches each day that ended more than two days ago in
`gate-ledger/ci/` in the git common directory. All worktrees of a clone share
that directory. A first run over 30 days takes a few minutes and uses the
GitHub budget of your account. When the rate limit stops it, run it again
after the reset: it continues with the days that are not in the cache. Use
`--refresh` when a rerun changed an old day.

### Local half

Each step in `hk.pkl` and each guard of this repository adds one line to
`gate-ledger/log.tsv` in the git common directory. git does not track the
file, and it stays on the machine. You can delete it at any time. The fields
have tabs between them: time, gate, commit, result, worktree folder,
reason, tree state and exit status. A line from an older checkout has no tree
state and no exit status. The log reads no file. It holds a command only when
`scripts/gate-run.sh` started that command, and then with all its arguments.
`scripts/gate-log.sh` writes every line.

| Gate name | Source |
| --- | --- |
| `pre-commit/<step>`, `commit-msg/<step>`, `pre-push/<step>` | A step in `hk.pkl`. A new step gets its line with no extra code. |
| `pre-commit/*`, `pre-push/*` | A command that skips the whole hook. |
| `run/<command>` | A command that `scripts/gate-run.sh` started. |
| `command-guard/installed-fallow`, `command-guard/cargo-output` | `.claude/hooks/pre-bash-guard.py`. It adds a `pass` line only for a command that the gate judges. |
| `edit-guard/comment-quality`, `stop-guard/comment-quality` | `scripts/check-comment-quality.mjs` as a Claude hook. |

The results are `pass`, `fail`, `skip`, `not-run` (a tool is missing or no
file is in scope) and `aborted` (a signal stopped the check). When a step
fails, hk stops the other steps, and those steps add no line. In a pre-commit
hook, the commit is the parent of the new commit. So a pre-commit gate and a
guard never count as `flaky`.

The skip reason is the flag that skipped the gate. To add a note, set
`GATE_SKIP_REASON` in the same command:

```bash
GATE_SKIP_REASON="server error after a green hook" HK=0 git push
```

The ledger sees these skips:

- `HK_SKIP_STEPS`, in each shell. hk still runs then and reports the steps.
- `--no-verify`, `HK=0`, `HK_SKIP_HOOK` and `git -c core.hooksPath`, only in a
  Claude session. git or hk does not start the hook then, so only the command
  guard can see the flag.
- `SKIP_FALLOW_AGENT_GUARD=1`, in a Claude session.

The command guard counts the command before it runs, so a commit that then
fails still counts as a skip. The ledger does not hold the guards that a
person installs outside this repository.

A failed log write never changes the result of a gate. A step writes its line
in the background and does not wait for it.

### Gate receipts

A receipt is a log line that proves one run of a gate on one commit. Use the
receipts to say which gates passed. Do not say it from memory.

```bash
node scripts/gate-receipts.mjs                    # HEAD
node scripts/gate-receipts.mjs <commit> --markdown # a table for a pull request
sh scripts/gate-run.sh npm run verify:fast        # run a command, add a receipt
```

The script prints each `pre-push` step in the `hk.pkl` of the commit, and each
`run/<command>` for the commit. The last run on the clean commit decides.

| Result | Meaning |
| --- | --- |
| `passed` | The last run on this commit ended with exit status 0. The detail names the tree when the push [reused a pass](#reused-passes). |
| `failed` | The last run on this commit ended with another exit status. |
| `skipped` | No run on this commit counts, and a skip flag skipped the gate. The detail shows the flag and the note. |
| `not needed` | The commit changes no input of the gate, so the push skipped it. The detail shows the base branch. The gate then does not count as required. |
| `not run` | No run on this commit counts, or the last one ended with the status of a signal. The detail shows the reason. |

These rules apply:

- A run counts only when the tree was clean, also of untracked files, when the
  gate started and when it ended. The commit must be the same at both times.
- A run on another commit does not count, also when both commits have the same
  tree. A push of the new commit then [reuses the pass](#reused-passes) of a
  Rust step, and adds a line for the new commit. The `cargo-fallow` and
  `file-length` steps compare the commit with the base branch, so a rebase can
  change their result.
- Only the `pre-push` steps need a receipt. They run on a commit that exists,
  and a CI job repeats each of them. A `pre-commit` or `commit-msg` step runs
  before the commit exists, so it cannot give a receipt.
- To get the receipt of one step, run
  `hk run pre-push --step <step>` on the clean commit.
- `--markdown` leaves out the note of a skip and each `run/<command>`, because
  they are free text and a pull request is public. `--commands` adds the
  commands. Read them before you publish the table.

The script only reports. It does not block a commit, a push or a merge, and a
missing receipt does not change its exit status.

Receipts have these limits:

- The log is a text file on your machine. It finds a wrong claim, but it does
  not stop a person who edits the file.
- Exit status 0 is the only proof. A command that skips its own work and exits
  with 0 shows as `passed`, unless it calls `scripts/hook-not-run.sh`.
- A skip that the ledger cannot see shows as `not run`. The same applies to a
  step that `hk` stops after another step failed.
- An edit that somebody reverts before the gate ends stays invisible. The same
  applies to a file that git ignores, and to a file with the
  `assume-unchanged` or `skip-worktree` flag.
- A receipt of `cargo-fallow` or `file-length` is about the base branch at the
  time of the run. The base branch can move after it.
- When two runs of one gate end at almost the same time, their lines can be in
  the wrong order.
- `scripts/gate-run.sh` writes the command text to the log. Do not put a
  secret in an argument.

### Receipts and the CI result

With both halves, `scripts/gate-ledger.mjs` compares pull requests with a
complete set of passed receipts with the other pull requests. It answers one
question: does a pull request with a complete set fail CI less often?

Each pull request branch counts one time, with its first complete CI run after
the first receipt in the log. Only receipts from before that run count. Two
pull requests with one branch name count as one. Release and Dependabot
branches do this, and few others.

| Group | Pull requests |
| --- | --- |
| `complete` | Each required gate has a `passed` receipt for the commit. A `not needed` gate is not required. |
| `incomplete` | The log has a `pre-push` line for the commit, but the set is not complete. |
| `none` | The log has no `pre-push` line for the commit. Dependabot and contributors are in this group. |
| `others` | The sum of `incomplete` and `none`. |

The report leaves out a push from an older checkout that writes no tree state.
It gives an answer when `complete` and `others` each have 200 pull requests.
With that number, a drop from 20% to 10% shows in 80% of the cases. The answer
is a 95% interval of the difference. It shows a relation, not a cause: compare
`complete` with `incomplete` too, because `none` holds other authors.

The first answer is due on 2027-01-29, after 30 full days of data:

```bash
node scripts/gate-ledger.mjs --since 2026-12-30 --until 2027-01-28
```

When a group is still too small on that date, run the command again each month
with a later `--until`. Do not stop at the first interval that leaves out 0
by a small margin: each extra look makes a chance result more likely.

### When to repair or remove a gate

Read a window of 30 days or more. Do not judge a gate that fired fewer than
10 times by its shares. Read some of the failures first: the ledger counts
results, and it does not know if a failure was a real problem.

| Ledger | Meaning | Action |
| --- | --- | --- |
| Most of `fired` is `fixed` | The gate finds problems that people then fix. | Keep it. When it fires often in CI, add the same check to a local hook. |
| `flaky` is 10% of `fired` or more | The result depends on more than the commit. | Repair it: find the outside input, for example another repository or the network. |
| `again` is a third of `fired` or more | The message does not tell how to fix the problem. | Repair the message or give the fix command. |
| `skipped` is a third of `fired` or more | The gate blocks valid work, or its fix costs too much. | Read the reasons. Narrow the gate or make it faster. |
| It fails often on `main` with no fault in the merged change | People learn to ignore a red `main`. | Repair it before other gates, or move it to release validation. |
| `fired` is 0 over 90 days | The gate is not necessary, or it is broken. | Break the rule on purpose. Repair the gate when it stays green. |

Remove a gate only when the ledger shows no `fixed` failure and another gate
covers the same problem, or the problem cannot occur. Name the other gate in
the pull request. A gate for a rare and expensive problem, for example a
security check, can stay with 0 failures.

## File size

A source file over 2000 lines must not grow. Two checks hold this limit:

- `cargo fallow size` checks `.rs` files.
- `fallow audit` checks `.mjs` and `.ts` files with `health.maxFileLines`.

### Rust files

The `file-size` pre-commit step runs `cargo fallow size --staged
--fail-on-growth` when a staged `.rs` file is over the limit and has more lines
than its `HEAD` version. No other file can fail the command, so
`scripts/hook-file-size.mjs` does not start it for them. The limit is 2000 lines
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

All three also pass `--base` with the base branch, so they enforce the
file-growth gate. The pre-push step and `npm run verify:fast` do this through
`scripts/hook-cargo-fallow.sh`.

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
Every push to `main`, including release commits, runs analysis. `verify:fast`
always runs the full command. The pre-push step uses the rules of
[Hook parity](#hook-parity). CI requests JSON output to avoid the action's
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
  - The source rules keep the semantic client in `fallow-type-aware` and the
    process-tree code in `fallow-process`. By default, a source rule matches tokens.
    Set `match = "text"` to check comments and strings too.
  - To deny each longer name that contains a pattern, keep the token match. Add
    the rule to `LONGER_NAME_RULES` in
    `crates/cli/src/architecture_boundaries_source_rules.rs`.
  - `parse-through-parse-bounded` lists each file with production parser
    calls and the count. A new call needs `parse_bounded` and a higher `max`.
    An entry with fewer calls than `max` fails, so the list stays exact. An
    entry with `require = ["parse_bounded("]` must also call `parse_bounded`.
  - cargo-fallow counts the uses in the `fuzz/` workspace, so an item that a
    fuzz target calls keeps its `pub`.
  - `hosts-use-engine` rejects dependencies on the CLI and core from LSP,
    MCP and Node. `no-api-facade` rejects references to the retired API
    crate in Rust files. Use `fallow_engine::programmatic` for typed runs.
  - `analysis-runs-through-programmatic` checks production code in the CLI,
    LSP, MCP and Node. Call the run functions in `fallow_engine::programmatic`
    to start analysis and to select the artifacts that a host needs.
  - `explicit-type-reexports` rejects a glob re-export of the internal type
    modules from `fallow-engine`, `fallow-type-aware` and `fallow-similar`.
  - `miri-build-compiles` finds a path from `cfg(test)` code to an item that
    the Miri build does not compile, for example a `not(miri)` test module.
- `complexity`: a function over the cognitive limit of 25 or the cyclomatic
  limit of 20. With `cyclomatic-policy = "flat-match"`, a `match` with no
  guard and no decision in an arm counts as one decision.
  `cargo-fallow-baseline.json` holds the functions that were over
  a limit when the gate started. It can hold only complexity findings, and
  `scripts/repository-policy.test.mjs` fails on another check. A new function
  over a limit fails. When you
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
`target/debug/fallow` when it exists, else a `fallow` on the `PATH`. It uses
the `fallow` on the `PATH` only when its major version is the major version in
`Cargo.toml`. When it finds no usable binary or no base ref, it prints a note
and passes, because CI still runs the check. The script starts the audit only
when a changed `.mjs` or `.ts` file is near or over the limit, or when a gate
config file changed. No other change can fail the audit.
`scripts/changed-long-files.mjs` finds these files:

```bash
fallow audit --config scripts/fallow-file-length.json --base <merge-base> --no-css --quiet
```

The script gives the merge base of `HEAD` and the ref to `--base`, not the
ref. An installed `fallow` of version 4.0.1 or older reads the base files at
the ref itself. When the base branch removed lines from a long file after the
branch started, such a compare shows growth that the branch did not add.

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

Fallow 3.x uses disk cache versions below 4000. Fallow 4 starts at 4000.
When a sync from `main` into `v4` brings a conflicting cache version bump,
keep the `v4` number and add one. Apply the same rule to the Impact store.
Keep the shared update check format compatible with both readers.

The `Version bumps against the base` step of the CI `JS Lint and Format` job
checks each `*CACHE_VERSION` and `*SCHEMA_VERSION` constant in the Rust
sources. The step reads the net change that the non-merge commits of the
pull request make to each constant. It fails when the pull request head has
the same value as the current base branch for such a constant. A merge of
the base into the branch moves the merge base, so the step does not use the
merge base. A removal and a bump that the branch reverts again do not count.
When a branch moves a constant to another file or name, add the old and the
new place to `MOVED_VERSIONS` in `scripts/check-version-bumps.mjs`. The step
then compares the constant at both places.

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
formatting and code that compiles only with `test` do not change the hash. The pin covers only `fallow-graph`. An extraction change that preserves the
serialized graph format raises only `CACHE_VERSION`, because the graph cache key
includes `CACHE_VERSION`. A change to the serialized graph format or to plugin
code that alters the graph without a new hash input still raises
`GRAPH_CACHE_VERSION`.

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
by the change. For a failed CI run, use the `also on <base branch>` result
of the `ship` monitor script.

### Reach evidence for a wrong result

A wrong result is a false positive, a false negative, or a wrong value in the
output. Its reach has one of two levels:

- observed: a user report from a real project shows it, or a run of current
  `main` on a public real project shows it. Record the report link, or the
  project, its revision, the command and the wrong output;
- constructed: only a generated, fuzzed or hand-written fixture shows it.

A source match in a real project is only a lead. It becomes observed reach
when a run of current `main` on that project shows the wrong result. When a
report gives only a reduced fixture, ask the reporter which project showed
it before you classify the report.

Do not land a fix for a wrong result with constructed reach. Such a fix costs
review time, new code paths and often a cache version bump, and it has no
known user. Apply these rules:

1. Before you file an issue for a wrong result, show observed reach. A
   generator, a fuzzer or code reading can find the candidate. Then run
   current `main` on public projects that can have the shape. File the issue
   only when a run shows the wrong result. Else drop the finding.
2. In triage, close an open issue with constructed reach as `Not planned`.
   Keep the fixture in the close comment, and state that a real project with
   the shape reopens the issue.
3. In review, mark a fix of a wrong result with constructed reach as
   `BLOCK`.

These defects need no observed reach:

- a crash, a panic, a hang or unbounded memory;
- a security finding;
- an autofix that damages code;
- a contradiction between two Fallow surfaces that the drift harness or
  another invariant test on `main` shows (see [`drift-contract.md`](drift-contract.md));
- a regression that the change under review causes.

A fix of an observed wrong result also covers the other shapes with the same
root cause, also when only fixtures show those shapes. A different root cause
in the same code path needs its own observed reach.

### Demand evidence for a new surface

A new surface is a command, flag, config key, environment variable, finding
rule or MCP tool that a user can see. Each one stays a compatibility promise
(see [Backwards compatibility](../backwards-compatibility.md)), and each flag
or key adds a state that other code must support. Its demand has one of two
levels:

- shown: the maintainer or a user asked for this surface, or asked for a
  result that Fallow cannot give today. A run on a real project that shows
  the missing result also counts;
- assumed: only the author of the change expects that a user wants it.

An open issue is not demand by itself, because an agent can write one from an
idea. Look in the issue for the person or the project that has the need. A
sentence such as "teams that want this have no way to do it" names neither,
so the demand is assumed. Ask the maintainer before you build such an issue.

A request for a result is not a request for a flag. Use the first option that
gives the result:

1. a better default, with no new surface;
2. an existing command, flag, key or rule;
3. a new surface.

Do not add a surface with assumed demand, and do not add a surface when option
1 or 2 gives the result. Remove it from the change. Do not file an issue for
it. In review, such a surface is a `BLOCK`.

These surfaces need no separate demand:

- the same option on another host, for example an MCP parameter for a CLI flag
  that has shown demand;
- a replacement or a migration path for a surface that a release removes;
- an opt-out that keeps an existing workflow possible after a default changes;
- a control that a security fix needs.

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

### Defect-class checklist

Match the branch diff against this table during implementation and review.
Keep push and pull request CI (`.github/workflows/ci.yml`) fast.
Put fast unit, contract, and invariant tests in `ci.yml`.
Route slow ecosystem, scaling, Windows Git Bash, and multi-step Action checks
to `.github/workflows/release-validation.yml`.
When a row marks a CI job as not yet automated, require local proof in the pull
request test plan instead of assuming CI covers it.

| # | Defect class | Diff trigger | Required evidence | CI placement |
| --- | --- | --- | --- | --- |
| 1 | Sibling isolation | Any rule or `crates/extract`, `crates/graph`, `crates/core`, or `crates/type-aware` change that adds a project-wide bailout or `Unknown` fallback. | Put the construct in one unrelated file. Assert that sibling-file findings do not change. | Fast test in `ci.yml`. |
| 2 | Gate exit codes and Action wrapper | Changes to CLI exit codes, `--fail-on-*`, `--gate`, `--only-analyses`, `crates/security` anchors or `stable_finding_id`, or `action/`. | Assert exit codes `1`, `2`, and `8`, plus adversarial `--gate new` and verdict-identity cases. Run `bash action/tests/run.sh` with a nonzero CLI exit after valid JSON. | Fast CLI tests in `ci.yml`; `action/tests/run.sh` in `Test GitHub Action`. |
| 3 | Rule-registry matrix | Changes to a rule code, `overrides`, `--fail-on-findings`, or baseline save, compare, or `prune` in `crates/config`, `crates/core`, `crates/engine`, or `crates/cli`. | Give each rule a contract in `crates/engine/src/rule_matrix_tests.rs`. The matrix checks `overrides` (applied or reported as ineffective), the exit code and shown severity of the findings gate, and baseline replay and `prune`. Check a `--production` baseline by hand when the change touches it. | `ci.yml` (`rule_matrix_tests` in the engine unit tests). |
| 4 | Package-manager layouts | Changes to dependency, peer, workspace, or companion resolution in `crates/core`, `crates/graph`, `crates/type-aware`, `crates/mutation-runner`, or `tools/`. | For an analysis change, add the package shape that it reads to `crates/core/tests/integration_test/package_manager_layouts.rs`. The test runs one project in the hoisted layout, the `pnpm` project and global virtual stores, the Bun isolated linker with and without `globalStore`, and the Yarn 4 `pnpm` linker. For a companion change, extend `npm/fallow/scripts/run-binary.test.js` or `tools/type-aware-sidecar/test/read-scope.test.mjs`. Check catalogs, `bunx --bun`, Yarn Plug'n'Play and Windows by hand. | `ci.yml` (`package_manager_layouts` is `unix`-only); the rest is manual (target: `.github/workflows/release-validation.yml`). |
| 5 | Smoke corpus and `audit --base` invariance | Changes to `crates/core/src/plugins`, CSS or SFC extraction, `audit` base snapshots, or workspace alias resolution. | Run [public-project comparison](#behavior-comparison-on-public-projects) (`--clone --cache-dir`). Verify `audit --base` no-op invariance on a pnpm monorepo with symlinks, extended tsconfigs, and gitignored outputs. | Fast unit tests in `ci.yml`; extended smoke and monorepo `audit --base` are manual until added to `.github/workflows/release-validation.yml`. |
| 6 | Scale and thread counts | Changes to workspace loops, plugin matching, tsconfig resolution, cache sizing, or parallel execution in `crates/core`, `crates/engine`, `crates/extract`, `crates/graph`, or `crates/cli`. | Keep linear work-count guards in `path_rule_index.rs`, `prefix_glob_index.rs`, `nested_aliases.rs`, and `scoped_aliases.rs`, the Nx/Next.js monorepo accuracy test in `monorepo_scaling.rs`, and the `--threads 1` and `--threads 2` harness in `crates/cli/tests/integration/scale_and_threads_tests.rs`. Check 500-package scaling and cache or payload bounds by hand when the change touches them. | `ci.yml` (scaling work-count guards, `monorepo_scaling`, and `scale_and_threads_tests`); 500-package scaling is manual (target: `.github/workflows/release-validation.yml`). |
| 7 | Major migration parity | Changes to `crates/cli/src/migrate` or breaking config, rule, or exit-code changes for a new major version. | Run the prior major binary (must exit `1` or `8`), run `fallow migrate v<N>`, and assert the new binary keeps that exit code before each `-rc`. | Unit tests in `ci.yml`; cross-major binary parity is manual until added to `.github/workflows/release-validation.yml`. |
| 8 | Mutation-runner cluster rerun | Any fix in `crates/mutation-runner` or `tools/mutation-runner` (instrumentation, child runners, reach selection, or adapters). | Rerun the mutation suite with `FALLOW_MUTATION_E2E_REQUIRED=1` and `FALLOW_REQUIRE_BUN=1`. Cover Vitest 5, Bun strict-mode subfolders, and framework plugins. | E2E and Bun checks run in `ci.yml` and `oracle-seeds.yml`; heavy framework matrix is manual until added to `.github/workflows/release-validation.yml`. |
| 9 | Windows Git Bash gate and multi-step Action cache | Changes to `crates/cli/src/setup_hooks/fallow-gate.sh`, shell parsing in `crates/cli/src/setup_hooks.rs`, or `action/` cache restore. | Test adversarial shell inputs (heredocs, quoted args, `cd C:/...`) under Windows Git Bash. Test multi-step Action runs (`audit` then `security`) sharing `.fallow`. | Unix parser tests run in `ci.yml` (`setup_hooks.rs` gate tests are `unix`-only). Windows Git Bash and multi-step Action runs are manual until added to `.github/workflows/release-validation.yml`. |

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
bare `fallow`, `security`, `health` and `duplication`. When a change touches facts
that other commands read, add each command with `--command`, for example
`--command flags` or `--command "duplication --mode semantic"`.

`--base-ref <ref>` and `--head-ref <ref>` replace `--base` and `--head`. The
script builds a debug binary of each ref in a temporary worktree. Without
`--head` and `--head-ref`, the script builds the working tree as the candidate.

The comparison above uses `--no-cache`, so it does not see a stale cache. A
change to extraction or graph facts must change the cache version. Without a
new version, a warm run of the new binary reads the facts that the old binary
wrote. `--cache-replay` checks this case:

```bash
node scripts/compare-binaries.mjs --cache-replay --base-ref "$(git merge-base origin/main HEAD)"
```

Use the merge base with the target branch of the pull request as the base.
A base with older cache versions makes the head binary refuse the cache, and
the replay then shows nothing about the change.

For each project and command, the script gives the runs a new cache directory
through an absolute `FALLOW_CACHE_DIR`, so the analysis caches stay out of the
project. A command option that writes a file, such as
`health --save-snapshot`, still writes to the project. The script runs these
steps:

1. Seed: the base binary runs with the cache on.
2. Probe: the head binary runs `fallow dead-code --performance`, with the
   config option of the command, on a copy of the seeded cache and with
   `--no-cache`. The parse cache counts show if the head binary reused the
   cache. The probe prints every dead-code finding, so it shows stale facts
   that the command filters out.
3. Replay: the head binary runs the command on the seeded cache.
4. Reference: the head binary runs the command with `--no-cache`.

Each pair gives one line:

- `IDENTICAL`: the head binary reused the cache, and each run on the cache
  equals its cache-free run.
- `STALE`: the replay or the probe differs from its cache-free run. The script
  writes each diff. Find the cause of the difference. A change to cached facts
  without a new cache version is one cause.
- `NOT_REUSED`: the head binary refused the parse cache for its version, and
  no run differs. This is the result of a correct version change.
- `ERROR`: a run failed, the seed wrote no cache, or the probe shows no reuse.

The script exits 1 on `STALE`, `ERROR` or an exit-code mismatch between the
replay and the reference. The default command set is bare `fallow`,
`security` and `health`. The mode refuses the `duplication` command, because the
probe reads the parse cache counts only. Bare `fallow` runs duplication too.
For the same reason, the mode shows a stale graph cache or duplication token
cache only through a `STALE` difference, not through the reuse counts.

The `Cache replay` CI job runs this replay on `fastify` and `vue-core` for a
pull request that changes a source of cached facts.
[CI placement](ci-placement.md#pull-request-only-ci-jobs) lists the paths.
The job uses the merge base with the base branch of the pull request as the
base ref. It runs on pull requests only. A change to cached facts in a path
outside that list does not start the job. Run the replay by hand for such a
change.

For documentation and agent discovery, validate a clean Git-visible tree,
classified root and maintainer documents, local links, repository source paths,
portable references, adapter drift, cross-repository contracts, and the docs
index.
