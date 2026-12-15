# Similar-code analysis

`fallow similar-code` is an opt-in, local semantic discovery workflow for
JavaScript and TypeScript functions. It complements the deterministic `duplication`
detector. `duplication` finds copied structure and near clones, while `similar-code`
finds functions that may express the same intent even when names, syntax, and
control flow differ.

The output is advisory. A model score is not a probability, proof of behavioral
equivalence, or refactor-safety decision. Raw results are always marked
`unverified` and never affect the normal Fallow exit status, audit gate, SARIF,
LSP diagnostics, VS Code diagnostics, or auto-fix.

## User flow

The `fallow` npm package does not install the companion. A project that uses
similar-code discovery installs `fallow-similar-code` at the same version as
`fallow`. The first model download then requires an explicit human decision:

```bash
npm install --save-dev fallow-similar-code@<fallow version>
npx fallow similar-code status
npx fallow similar-code setup --local
```

The launcher finds the companion with the same rules as the type-aware
companion: next to the `fallow` package, or from the project root in the same
`node_modules` tree. A global `fallow` needs a global companion. For npx,
start both packages together with
`npx -p fallow@<version> -p fallow-similar-code@<version> fallow similar-code`.
An MCP client that starts `npx fallow-mcp` needs the same `-p` pair.

A `fallow` binary from Homebrew or `cargo install` has no npm launcher. It
finds the companion only next to the real path of its own executable. Copy
`fallow-similar-code` from the release archive of the same version and
platform into that directory, or install `fallow` and the companion from npm.

For Homebrew, the directory is the `bin` directory of the Cellar, for example
`/opt/homebrew/Cellar/fallow/<version>/bin`. It is not the directory of the
`/opt/homebrew/bin/fallow` link. A Homebrew upgrade installs `fallow` in a new
Cellar directory, so copy the companion of the new version again.

The error names this directory and leaves out the npm project commands when
two conditions are true:

- The executable name is `fallow`, `fallow-lsp`, `fallow-mcp`, or
  `fallow-multicall`.
- The real path of the executable has no `node_modules` directory.

Any other process, for example `node` with the Node-API addon, gets the npm
commands.

For a non-interactive setup that the user has already approved, add `--yes`.
Project config, MCP, Node API calls, and model output cannot authorize setup.

Run discovery and save its independent JSON envelope:

```bash
npx fallow similar-code --format json --quiet > similar-code.json
```

Inference stays local and offline. A cold run may take several minutes on a
large repository because every admitted function needs an embedding. Later
runs reuse a user-local vector cache. Each entry is keyed by the digest of the
function source, so the cache does not depend on the path of the checkout. In a
Git repository, the main checkout and all linked worktrees share one store,
namespaced by the canonical common Git directory. A new worktree embeds only the
functions that no sibling worktree embedded. A linked worktree shares the store
only when the common Git directory has an admin entry
(`worktrees/<name>/gitdir`) that names the `.git` file of the worktree.
Outside Git, and for a `.git` file without that admin entry (for example a
submodule), the store is namespaced by the canonical project root. A save waits up to 10 seconds for a
concurrent writer, then merges its entries with the entries on disk.
File, changed-file, diff, and workspace scopes prioritize matching functions
before hard limits and compare only pairs with at least one fully matching
endpoint. A deterministic background sample preserves useful context inside the
comparison budget. `--top` limits only the returned candidates.

Each `candidates[]` entry contains two root-relative function locations, a
model-specific cosine score and band, `candidate_id`, `review_key`, explicit
`verification_status: "unverified"`, evidence availability, and read-only next
actions. The envelope also records the exact provider, model revision, artifact
digest, parameters, cache accounting, limits, skips, and per-phase completion.
Only `completion.status: "complete"` makes an empty candidate list conclusive
for the admitted scope.

Use that same unchanged discovery document to inspect one exact candidate before
judging it. Do not rerun discovery between inspection and review:

```bash
npx fallow similar-code inspect <candidate_id> \
  --candidates similar-code.json --format json --quiet
```

The candidate document is a bounded snapshot handoff. Inspect selects exactly
that `candidate_id` from the original envelope and does not rerun provider
retrieval or global ranking. It re-extracts only the candidate's two endpoints
from the current project root and requires both `source_sha256` values to still
match. Changed, missing, ambiguous, or out-of-root source fails closed instead
of silently inspecting a different candidate. Human output prints the complete
snapshot-based command.

Inspect reproduces the candidate against the current source and adds bounded
source windows plus deterministic context where available: graph relationship,
entry-point reachability, callers, callees, CODEOWNERS ownership, recent churn,
related tests, and overlap with deterministic clone groups. Missing evidence is
reported explicitly. Runtime evidence is reserved in the contract but is not
requested in version 1. The review can check equivalence claims at runtime;
see [Runtime check of equivalence claims](#runtime-check-of-equivalence-claims).

Write a separate verdict document:

```json
{
  "schema_version": "1",
  "verdicts": [
    {
      "candidate_id": "sc_example",
      "review_key": "scr_example",
      "candidate_worthy": true,
      "behaviorally_equivalent": false,
      "refactor_safe": false,
      "outcome": "related-but-distinct",
      "rationale": "Both normalize input, but one preserves empty values."
    }
  ]
}
```

Review matches a verdict to a candidate by `candidate_id` first. A verdict
with an unknown `candidate_id` matches by its `review_key` instead. The
`review_key` hashes only the two function sources, so two candidates can
share it when a function is copied verbatim. Verdicts that match by
`candidate_id` can therefore repeat a `review_key`. A `review_key` must be
unique only among verdicts that match by `review_key`, and review does not
apply such a verdict when its key matches more than one candidate.

Join it without changing the raw discovery document. `inspect` and `review`
must receive the same `similar-code.json` snapshot:

```bash
npx fallow similar-code review \
  --candidates similar-code.json \
  --verdicts verdicts.json \
  --require-verdict-for-each-candidate \
  --format json --quiet
```

The three judgment axes remain independent. `refactor_safe: true` requires
`behaviorally_equivalent: true`, which requires `candidate_worthy: true`.
Unknown judgments use `null`. The domain outcome is one of
`same-responsibility`, `related-but-distinct`, `intentional-duplication`,
`unrelated`, or `needs-human-review`.

## Runtime check of equivalence claims

`fallow similar-code review --check-runtime` checks each matched verdict with
`behaviorally_equivalent: true` against recorded inputs. It uses the inputs
that `fallow mutation --record-args values` stored in the gitignored cache
directory, and the replay request of the mutation runner companion with no
active mutant.

The check runs a claim only when each gate passes:

- Both functions still match the location and `source_sha256` of the
  candidate document.
- Both functions are top-level exported functions. A method is not checked.
- Both functions declare the same number of parameters.
- Both functions have a `values` recording from the last 7 days. The record
  pass of a large test suite can need a longer `--setup-timeout`.
- A recorded input of one function has a shape that the other function also
  received.

The check takes up to 3 such inputs from each function, sorted by input id.
It calls each function 4 times for each input, each call in a fresh module
instance with the fixed clock and `Math.random` seed of the replay. A result
is stable when all calls of one function give the same outcome and value.
When the stable results differ, the check calls both functions again with a
clock one day later and the next seed. The difference is a contradiction only
when both functions give the same results again. A result that reads the
clock or `Math.random`, also through a value that the load of its module drew
first, is `unstable` instead.

A module that does not load, or a replay process that ends before its call
returns, is no result of the function. The claim is then `not-checked`.

Each checked candidate gets a `runtime_check` object:

- `contradicted`: both functions gave a stable result for `input_id`, and the
  results differ. `left` and `right` hold the outcome and a short text of
  each result. Fallow reports the contradiction and does not say which
  function is right.
- `no-contradiction-found`: each input gave the same stable result on both
  functions. This is no proof of equivalence.
- `unstable`: a function gave different results for the same input, or its
  result changed with the clock or the seed.
- `timeout`: a call did not end before the 5 second call timeout.
- `not-checked`: a gate failed, a module did not load, or the test runner or
  the companion did not start. `reason` says why. A runner that cannot start
  does not stop the review: each claim gets `not-checked`.

The envelope gets `runtime_check` with the fixed values of the check. The
check reads no new inputs: it never generates arguments. It runs project
code, so it stays opt-in. It never changes a verdict, an outcome, or the exit
status. The output holds the input id and no argument values. The short
text of a result or an error message can still hold data from the
arguments, for example when a function returns its argument.

## Agent flow

MCP exposes two read-only tools:

- `find_similar_code` returns the raw candidate envelope. Scope it with
  `paths`, `workspace`, `changed_since`, `threshold`, `min_lines`, or `top`.
- `inspect_similar_code` accepts one `candidate_id` plus a typed `snapshot`
  containing the unchanged discovery `schema_version`, `generation`, selected
  `candidate`, `completion`, and `diagnostics`, then returns its inspect packet.

The `fallow://schema/similar-code-snapshot` resource serves
`crates/mcp/similar-code-snapshot-schema.json`. `npm run generate:contracts`
regenerates the file from the `schema` derive, and a schema-emit test fails when
the file is stale. The MCP server therefore builds without the `schema` feature.

For scoped discovery, `generation.scope.paths` is the sorted materialized scope
that actually reached analysis. It is provenance for auditing the run, not an
argument list to replay. Construct the MCP snapshot directly from the discovery
envelope and selected candidate. Inspect validates the snapshot endpoints
against current source without repeating global retrieval or ranking. The CLI's
candidate action renders the bounded `--candidates` command. An empty path list
with `active: false` means discovery was unscoped.

Both tools use a dedicated 15-minute subprocess window so a cold local run does
not require a generic timeout override. Operators can still set
`FALLOW_TIMEOUT_SECS` to choose a different bound.

Code Mode intentionally exposes neither tool because its maximum 30-second
execution window cannot satisfy the cold-run contract. Call the standalone MCP
tools directly; `fallow.run("find_similar_code", ...)` and the former
convenience aliases are not supported.

Neither tool downloads a model, writes verdicts, edits source, or turns a score
into a finding. If setup is missing, ask the user to run
`fallow similar-code setup --local` themselves. An agent should inspect source,
tests, callers, and side effects before it authors a verdict. It should abstain
with `needs-human-review` when the evidence is insufficient.

The Node API exposes `detectSimilarCode(options)` and a precise
`SimilarCodeReport` declaration for generation provenance, completion, skips,
diagnostics, and candidate actions. The npm loader resolves the
exact companion package, verifies its detached Ed25519 signature and embedded
digest, then supplies the trusted provider path to the Rust API. It does not
search project commands or `PATH`.

## Configuration

Only project-owned calibration belongs in config:

```json
{
  "similarCode": {
    "threshold": 0.8,
    "minLines": 3,
    "ignore": ["src/generated/**"]
  }
}
```

Provider identity, model selection, executable paths, downloads, credentials,
and consent are deliberately not configurable. `threshold` is specific to the
pinned model and remains a discovery cutoff, not a universal quality score.

Clear derived project vectors without removing the user-level model:

```bash
npx fallow similar-code cache clear --yes
```

In a Git repository, this command clears the shared store, so it also removes
the vectors of the sibling worktrees. It also removes the store of this
checkout that earlier releases wrote under the root-path namespace. A run that
finds such an older store moves its entries into the shared store and then
removes the older store. A sibling worktree that has not run since the upgrade
still has its older store, and its next run moves those entries into the
shared store.

## Trust and privacy boundary

The companion is native Rust built with Candle. It uses the pinned
`jinaai/jina-embeddings-v2-base-code` revision declared in
`crates/similar/similar-code-protocol.json`. Setup verifies exact artifact sizes and
SHA-256 digests. Analysis runs with network-related environment removed and an
offline marker set. Source fragments are sent only to the local companion over
bounded stdio and are not persisted. The persistent cache contains vectors
keyed by full source digest plus model, extraction, and parameter provenance.

The CLI accepts a sibling companion file first, as in the release archives.
Otherwise it accepts the path that the `fallow` npm launcher passes in
`FALLOW_SIMILAR_CODE_PROVIDER`: the binary of the exact-version
`fallow-similar-code` package. The launcher verifies that package first, and
the Rust code verifies the detached Ed25519 signature of the binary against the
compiled-in release key again. This check rejects a stale, damaged or unsigned
path. It does not defend against a process that controls the environment or
the install directory of Fallow: such a process can swap the file after the
check, or start other code directly. The Node adapter accepts only an
exact-version package path that its loader verified first. Project config,
`PATH`, project-local executables, remote providers, and provider-returned paths
are outside the trust boundary.

## Architecture and ownership

The capability follows the normal pipeline with an isolated provider boundary:

```text
config -> discovery -> function extraction -> local vector cache
       -> verified local embedding -> bounded comparison -> raw output
       -> inspect enrichment -> external verdict join
```

Ownership is split as follows:

- `crates/extract/` and `crates/engine/src/source.rs` own deterministic function
  extraction and source digests.
- `crates/engine/src/similar_code.rs` owns provider-neutral validation,
  admission, comparison, stable identities, and ranking.
- `crates/similar/src/similar_code/` owns trusted companion discovery, protocol,
  vector persistence, and local transport.
- `crates/similar/src/similar_code/runtime.rs` owns orchestration, scope, inspect
  enrichment, and verdict joining.
- `crates/mutation-runner/src/runtime/similar_code_runtime.rs` owns the runtime check of
  equivalence claims.
- `crates/output/src/similar_code.rs` owns independent public envelopes.
- `tools/similar-code-sidecar/` owns model setup and Candle inference.
- `npm/fallow-similar-code*` owns exact-version companion distribution.
- CLI, MCP, and NAPI remain thin adapters over the shared API.

The release workflow must publish the companion platform packages and root
package before consumers that declare the optional dependency. The main
platform packages carry only the multicall binary. The release archives on
GitHub still carry the sidecar beside the CLI binaries.

## Version 1 boundaries

Function extraction intentionally admits supported named top-level functions,
bound function and arrow declarations, and named methods on supported
top-level classes and objects. Nested callbacks, constructors, accessors,
computed methods, and other unsupported syntax stay outside version 1. Their
omission is reported through extraction skips and partial completion rather
than treated as proof that no similar code exists.

Version 1 intentionally does not run from bare `fallow`, `audit`, `duplication`,
GitHub Action gates, GitLab gates, SARIF, LSP, VS Code, or auto-fix. Those
surfaces require measured precision and a separate product decision. It also
does not accept third-party models or remote inference. Expanding either
boundary requires a versioned protocol and output-contract review.
