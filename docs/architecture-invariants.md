# Architecture Invariants

Check these crate and protocol boundaries before adding a feature.

## System Overview

Fallow has three layers:

1. Fact and analysis crates build deterministic project knowledge.
2. Contract crates shape that knowledge into stable public data.
3. Protocol adapters expose the data through CLI, LSP, MCP, NAPI, editor, and
   CI surfaces.

The core crates are:

| Crate | Role |
| --- | --- |
| `fallow-types` | Shared typed contracts, issue metadata, suppressions, and envelope data. |
| `fallow-report-protocol` | Language-neutral report contract: the JSON error document, gate outcome types, exit codes, and the wire version. It depends on no workspace crate and on no JavaScript type. |
| `fallow-config` | Config loading and typed configuration. |
| `fallow-io` | File guards, audit snapshot paths, and atomic writes. |
| `fallow-process` | Shared child-process lifecycle, process-tree termination, and `HostPaths`, the one reader of the home folder, the per-user folders and `PATH`. |
| `fallow-code-mode` | Opt-in worker host for evaluating `fallow.config.{ts,mts,js,mjs}` files over a framed stdio protocol. |
| `fallow-mutation` | Pure mutant site discovery, mutant ids, and mutation-switching instrumentation. It depends only on Oxc crates. |
| `fallow-extract` | Parser-facing facts from source files. |
| `fallow-graph` | Module graph, dependency traversal, cycles, and impact facts. |
| `fallow-security` | Security matcher catalogue and candidate helpers. |
| `fallow-core` | Internal detector backend used by `fallow-engine` for private detector phases. |
| `fallow-engine` | Session, discovery, parsing, graph construction, and typed analysis orchestration. |
| `fallow-output` | Shared output contracts, action builders, summaries, SARIF builders, and reusable formatter pieces. |
| `fallow-type-aware` | TypeScript companion client and optional mutation test integration. |
| `fallow-similar` | Similar-code companion client and protocol. |

The protocol adapters are `fallow-cli`, `fallow-lsp`, `fallow-mcp`, and
`fallow-node`. They translate options, call `fallow_engine::programmatic`,
and serialize the result. The engine selects the passes and decides which
passes can share a file walk, parse, or report. Hosts supply companion
callbacks when a request needs semantic data.

## Dependency Rules

- Foundation and analysis crates must not depend on protocol adapters.
- `fallow-io` depends on no workspace crate. Use it for file guards and atomic writes.
- `fallow-process` is an independent infrastructure foundation. It must not
  depend on another workspace crate.
- `fallow-report-protocol` depends on no workspace crate and no JS type. Other
  fallow tools use it, so a JavaScript-specific type must not move into it.
- `fallow-core` is a backend implementation crate, not a supported embedder
  surface. `fallow-engine` owns the adapter boundary and is the only product
  crate that may depend on it directly.
- `fallow-config`, `fallow-core`, `fallow-extract`, and `fallow-graph` must
  not depend on `fallow-code-mode` (`static-analysis-crates-do-not-depend-on-code-mode`).
  `fallow-engine` injects the `CodeConfigEvaluator` implementation into
  `fallow-config` when a host explicitly trusts code configs.
- LSP, MCP and Node may call `fallow-engine` and `fallow-output` directly.
  They must not depend on `fallow-cli` or `fallow-core`.
- Import shared types from the crate that defines them. Use
  `fallow_engine::programmatic` for typed analysis.
- `fallow-output` must not start analysis by depending on `fallow-core`,
  `fallow-engine`, `fallow-type-aware` or `fallow-similar`.
- Analyzer logic belongs in the lowest crate that already owns the required
  facts. Do not put detector behavior in CLI, LSP, MCP, NAPI, or VS Code code.
- `fallow-type-aware` is the sole Rust owner of the optional TypeScript semantic
  protocol, including request and response types, validation, conservative
  reconciliation, binary discovery, and subprocess invocation.
- Protocol adapters must not define semantic wire types, validate semantic
  responses, reconcile semantic findings, or manage the semantic child
  process. They may select options, call `fallow-type-aware`, render the typed result,
  and apply their surface-specific exit policy.
- Shared child-process lifecycle behavior belongs in `fallow-process`; adapters
  must not fork their own timeout, process-tree setup, termination, or cleanup
  implementation.
- `fallow-engine` owns git ref and root detection. `repo_refs` is the only owner
  of base-ref detection, the short HEAD SHA and the base analysis root, and a
  protocol adapter must call it instead of spawning git for those facts. A git
  spawn in an adapter is for a fact the engine does not model, such as worktree
  lifecycle or a coverage upload envelope, and the CLI boundary test names each
  one.
- `fallow-config` owns the run plan. A surface builds a `RunRequest` and reads
  no selection key.
- Public contract crates should avoid CLI-only assumptions. A contract should
  still make sense for API, MCP, LSP, and NAPI consumers.

Run the cheap crate-edge gate while changing workspace dependencies:

```bash
cargo fallow boundaries --fail-on-issues
```

The rules are in `[workspace.metadata.fallow.boundaries]` of the root
`Cargo.toml`. cargo-fallow reads the crate edges from `cargo metadata`. The
source rules in the same table guard source-level invariants, such as backend
adapter containment and shared output-helper ownership. A `require` pattern
names code that a file must contain. The `architecture_boundaries` Rust tests
hold the checks that a rule cannot express, such as the order of two calls or
two copies that must agree. The `source_rules` tests read the patterns of the
rules. They also find a longer name that contains a pattern, and a file that
cargo-fallow skips because it cannot parse it. Repository policy tests and
contract generation guard type-aware manifest/docs drift plus protocol and
package parity.

## IO And Cache Rules

- Filesystem discovery, config loading, package manager detection, and parse
  cache ownership belong in session/runtime setup, not output formatting.
- The engine function `fallow_engine::project_config::load_config_file` is
  the one loader of the config file. The project config entry points of the
  engine, the programmatic runners and each config read of the CLI
  call it, so each surface gets the same trust policy for remote `extends`
  and the same error detail. The
  source rule `config-load-through-engine-loader` in the root `Cargo.toml`
  denies a direct call of `FallowConfig::load`, `load_with_options`,
  `find_and_load` or `find_and_load_with_options` in production code. It
  also denies a function path such as `map(FallowConfig::load)` and an
  alias such as `use fallow_config::FallowConfig as Config`. Config discovery
  also runs in the engine loader: the rule denies
  `FallowConfig::find_config_path`, and a site that only checks whether a
  config file exists, or that writes to it, calls
  `fallow_engine::project_config::find_config_file`. Its allow list holds the
  engine loader, the fixability check of `fallow-config` (which cannot call
  the engine) and the config parse bench, each with the exact count of calls.
- A session of a release build comes from a resolved run
  (`fallow_engine::resolved_run`): `Runnable::open_session` or
  `open_session_adjusted`, or `fallow_lsp::editor::EditorAnalysisSession::open`. The
  constructors that load or take a config without a run
  (`AnalysisSession::load*`, `AnalysisSession::from_config`, the
  `EditorAnalysisSession::load*` constructors, the `config_for_project*`
  loads, `ProjectConfig`) exist only under `cfg(test)` and the `testing`
  feature of `fallow-config` and `fallow-engine`. Only a
  `[dev-dependencies]` entry may turn that feature on; the test
  `crates/cli/src/testing_feature_tests.rs` reads each manifest and fails on
  another entry.
- Each CLI command option struct takes a resolved run. A benchmark hook or a
  unit test resolves its run through `cli_production::benchmark_run`.
  `AnalysisSession::from_resolved_config`, `ProductionFlags` and
  `ConfigFile::{for_analysis, validate, resolve}` exist only under
  `cfg(test)` and the `testing` feature of `fallow-engine`.
  `crates/cli/src/config_load_guard_tests.rs` counts each CLI production call
  that loads a config outside the resolver.
- The resolver reads each run variable of `fallow_config::EnvVar` from the
  `EnvSnapshot` of the run. `crates/cli/src/env_read_guard_tests.rs` fails
  when a production file outside its list holds a string literal that is the
  name of a run variable.
- The base side of a comparison with a base ref resolves through
  `fallow_engine::resolved_run::resolve_base_run`: the inputs of the head run
  on the base root, with the config file of a `BaseConfig` rule. `Head` reuses
  the head config file; `BaseCopy` reads the copy of that file in the base
  checkout, else discovery from the base root. `fallow security` uses
  `BaseCopy`. The base passes of `fallow audit` use `HeadOnly`, and its
  own-config pass resolves through `resolve_base_own_config_run` with
  `BaseUsage`.
- Output formatting should work from typed evidence already passed to it. It
  must not crawl arbitrary project files to complete a report.
- Cache expansion needs invalidation tests and visible fallback behavior before
  it becomes part of a public workflow.
- A warm run of a persisted cache must give the same result as a
  `--no-cache` run. The cache model tests in
  `crates/engine/tests/integration/cache_model` check this for the graph,
  extract and duplication caches over edit sequences. The tests in
  `crates/mutation-runner/src/mutation/cache_model` check it for the mutation result
  cache: they run the real Vitest and `bun test` runners, trace the project
  files that each runner reads, and check that an edit of each traced file
  changes the result cache key. A new runner input needs a key part and a
  step in that template. They also check that the
  graph cache key covers each path that import resolution reads, through the
  `read-trace` feature of `fallow-graph`. A new resolver read of a file goes
  through `crate::read_trace`, so that the check sees it. The same helpers
  report each path that resolution checks and does not find to
  `crate::missed_probes`. The graph cache stores these paths and the
  resolved targets that discovery does not list. A warm run refuses the
  cache when a stored missed path exists or a stored target is gone. The
  helpers also report each package manifest below `node_modules` that
  resolution reads. For a Bun install, the graph cache stores the `version`
  of each of these manifests (`crate::installed_versions`), and a warm run
  refuses the cache when one of the versions changed. A new kind of resolver
  input needs a step in the templates of these tests.
- A run stores no graph cache when import resolution read a tsconfig input
  that the cache key does not cover. `PipelineTimings::graph_cache_skip` then
  names the reason and the path, and `--performance` prints them. A new
  `extends` form must be in the walk of `fallow_config::tsconfig_linked_files`,
  or each project that uses the form loses its graph cache. For an `extends`
  of a package, `crates/graph/src/resolve/missing_tsconfigs.rs` does the lookup
  again. It records each missed path, also inside an install and above the
  root, because a build step can create the config without a change to an
  install marker. It also records a hash of each manifest that the lookup
  reads, because the fields of a manifest select the config.
- The graph cache has two levels of reuse. A run reuses the persisted graph
  only when each file has the same content hash. When a content hash differs
  and each file kept its resolve hash, the run reuses the resolver payload
  and builds the graph again from the new modules. The resolve hash
  (`resolve_inputs_hash` in `crates/graph/src/cache/resolve_hash.rs`) covers
  the facts of a module that import resolution reads, and each field of the
  import and re-export values that the resolver payload stores. A new
  resolver input from a parsed module must join that hash. A project with
  auto-import rules gets no second level: that pass reads the exports and
  the body facts of every module, so the resolve hash of such a project is
  the content hash. The `SwapBodyUse` step of the cache model tests makes an
  edit of that kind, and
  `body_edit_reuses_the_resolver_payload_and_matches_the_cache_free_run` in
  `crates/core/tests/integration_test/graph_cache_transparency.rs` checks
  that such a run resolves no specifier.
- Runtime and cloud data must enter through explicit options or typed evidence
  fields. Static analyzers should not hide network or filesystem side effects.

## Contract Rules

New issue kinds and public fields must update the contract source first:

- issue metadata in `crates/types/src/finding_meta.rs`
- output envelope types and action builders
- schema generation and generated TypeScript/NAPI artifacts
- LSP diagnostics and MCP selectors when exposed there
- `fallow explain`, docs anchors, suppressions, filters, and summary rows
- generated contract surfaces tracked by `scripts/contract-surfaces.mjs`

Machine-readable output must stay deterministic. Sort findings before
serialization, keep stable fingerprints stable, and document additive vs
breaking schema changes in `docs/backwards-compatibility.md` when behavior
changes.

Root `kind` lists and other factual protocol inventories must be generated from
or drift-tested against `docs/output-schema.json`. Do not copy a stale list into
prose without a schema-backed test.

## Testing Rules

Analyzer work should cover:

- positive minimal fixture
- negative abstain fixture
- false-positive guard
- suppression and severity/filter behavior
- output contract shape and actions
- at least one distilled framework or real-project regression when the rule
  depends on framework conventions

Protocol work should cover:

- manifest, schema, or generated-type drift checks
- the protocol-specific surface, not only the core analyzer result
- fallback behavior when the adapter shells out or downgrades evidence

Release and claim work needs real-project smoke evidence before it is described
as user-visible behavior.

## Boundary Policy

These are final ownership rules:

- `fallow-core` can contain private detector mechanics and compatibility
  shims, but product Rust adapters should use typed
  `fallow_engine::programmatic` contracts. Workspace crate APIs are not semver-stable
  external consumer surfaces.
- Protocol-specific prose can remain local when it is intentionally
  audience-specific. Factual inventories must come from manifests, schemas, or
  drift-tested registries.
- CLI owns terminal interaction and command dispatch. Shared CI and formatter
  facts belong in `fallow-output` once findings are normalized.

When a change crosses a boundary, add or update a narrow guard that protects the
intended ownership rule.
