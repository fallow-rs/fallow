# Repository map

Use this file for a fast architectural map before editing or reviewing.

## Top-level layout

- `crates/config/`: configuration, framework presets, packages, and workspace
  metadata.
- `crates/types/`: shared discovery, extraction, reporting, and suppression
  types.
- `crates/io/`: file guards, audit snapshot paths, and atomic writes.
- `crates/extract/`: Oxc parsing, AST extraction, caches, complexity, and
  component file handling.
- `crates/graph/`: import resolution, module graph construction, reachability,
  re-export propagation, and cycles.
- `crates/core/`: detector backend, built-in plugins, and analysis-specific
  cross-reference logic.
- `crates/engine/`: discovery, command-neutral sessions, duplication, health,
  security orchestration, and typed results.
- `crates/output/`: typed output contracts, envelopes, schemas, and integration
  helpers.
- `crates/report-protocol/`: language-neutral report contract (error document,
  gate outcomes, exit codes). It depends on no workspace crate.
- `crates/type-aware/` owns the TypeScript companion client.
- `crates/similar/` owns the similar-code companion client.
- `crates/connect/`: HTTP clients, cloud authentication, CI posting, telemetry, feedback, and type-aware setup.
- `crates/cli/`: CLI commands, fixes, terminal output, and format dispatch.
- `crates/lsp/`: diagnostics, code actions, code lens, and hover.
- `crates/mcp/`: agent-facing MCP tools over shared APIs with explicit CLI
  fallbacks.
- `crates/napi/`: Node.js bindings for programmatic runs.
- `crates/multicall/`: packaged binary entry that dispatches CLI, LSP, and MCP
  modes.
- `packaging/crates-io/fallow/`: the `fallow` crate on crates.io. It is outside
  the workspace, and its binary calls `fallow_cli::run`.
- `crates/license/`: offline license verification and feature entitlements.
- `crates/security/`: data-driven security source and sink catalogue.
- `crates/mutation/`: pure mutant site discovery, mutant ids, and
  mutation-switching instrumentation by text splice. It depends only on Oxc
  crates, not on other workspace crates.
- `crates/mutation-runner/` owns mutation test execution, the embedded
  JavaScript companion and the `fallow-mutation` Wire v1 extension.
- `crates/coverage-runner/` owns coverage commands, the signed sidecar and cloud inspection.
- `crates/v8-coverage/`: V8 coverage parsing and normalization.
- `tools/similar-code-sidecar/`: pinned local Candle inference and model setup
  for opt-in semantic similar-code discovery.
- `tools/instrument/`: the Node.js package `@fallow-cli/instrument`, coverage
  instrumentation with wall-time sampling. It is a separate Cargo workspace,
  because its Oxc version follows `oxc_coverage_instrument`. It has its own
  version, and `release-instrument.yml` publishes it.
- `npm/fallow-similar-code*/`: exact-version companion and platform packages.
- `crates/benchmarks/`: internal Rust benchmark support.
- `editors/vscode/`: VS Code extension and LSP client.
- `editors/zed/`: Zed extension that starts `fallow-lsp`.
- `editors/nvim/` and `editors/jetbrains/`: setup guides for `fallow-lsp` in
  Neovim and in JetBrains IDEs (LSP4IJ).
- `tools/viz-frontend/`: browser visualization source, tests, and generated assets.
- `action/`: GitHub Action, scripts, jq filters, and tests.
- `ci/`: GitLab template, scripts, jq filters, and tests.
- `tests/fixtures/`: integration fixtures shared across crates.

## Pipeline

```text
config -> discovery -> extract -> resolve -> graph -> analyze -> output
```

Find the first incorrect stage before editing:

- Parser or syntax extraction problems usually start in `crates/extract/`.
- Resolution and workspace linkage usually start in
  `crates/graph/src/resolve/`.
- Reachability and re-export propagation belong in `crates/graph/src/graph/`.
- Detection and cross-reference behavior belongs in `crates/core/src/analyze/`
  or command-neutral engine code.
- Report contracts and shared formatters belong in `crates/output/`.
- Host-specific behavior belongs in MCP, LSP, editor, action, or CI adapters.

## High-value paths

### Extract

- `crates/extract/src/lib.rs`: parse entry point and cache-aware dispatch.
- `crates/extract/src/visitor/`: import, export, member, and dynamic patterns.
- `crates/extract/src/parse.rs`: parser and semantic pass.
- `crates/extract/src/cache/`: incremental parse cache.
- `crates/extract/src/complexity.rs`: complexity visitor.
- `crates/extract/src/sfc.rs` and `sfc_template/`: Vue and Svelte behavior.

### Graph

- `crates/graph/src/project.rs`: file registry and workspace metadata.
- `crates/graph/src/resolve/`: module resolution and aliases.
- `crates/graph/src/graph/build.rs`: graph edges and references.
- `crates/graph/src/graph/reachability.rs`: entry-point reachability.
- `crates/graph/src/graph/re_exports/`: barrel propagation.
- `crates/graph/src/graph/cycles.rs`: strongly connected components.

### Engine, API, and output

- `crates/engine/src/session.rs`: resolved project and session state.
- `crates/engine/src/resolved_run/`: the resolver of one run. It takes the
  `RunInputs` and the `EnvSnapshot` of a surface (`crates/config/src/run_inputs/`)
  and decides the selection, the production mode and the settings, each with
  its source. `env_policy.rs` is the table of the environment variables that
  each surface and command reads. `parity.rs` is the harness of the run
  parity matrix (`tests/fixtures/run-parity/cases/`). Each surface row wires
  its real translator: `crates/engine/src/programmatic/run_parity_tests.rs`,
  `crates/napi/src/run_parity_tests.rs`, `crates/lsp/src/run_parity_tests.rs`,
  `crates/mcp/src/tools/run_parity_tests.rs` and
  `editors/vscode/test/run-parity.test.ts`, which compares the initialization
  options of the extension with the `lsp` input of a case.
- `crates/engine/src/results.rs`: engine result carriers.
- `crates/engine/src/duplication.rs` and `duplication_detector/`: duplication
  orchestration and detection.
- `crates/engine/src/similar_code.rs`: provider-neutral semantic candidate
  admission, vector validation, comparison, ranking, and stable identities.
- `crates/similar/src/similar_code/` and its `runtime.rs`: verified local
  provider transport, vector cache, orchestration, inspect evidence, and verdict
  joining.
- `crates/engine/src/health/`: scoring, hotspots, targets, and coverage gaps.
- `crates/engine/src/test_paths.rs`: the shared test-path predicates.
  `is_test_code_path` matches test code only. Audit test adjacency, the audit
  diff-risk test rules, and similar-code related tests use it.
  `is_test_path` also matches test support (mocks, fixtures, and snapshots).
  Hotspots, the human check split, orientation, and the audit branching split
  use it. Do not add a private copy. A caller that must also skip other paths
  adds them on top.
- `crates/engine/src/programmatic/runtime/`: typed programmatic run entry points.
- `crates/output/src/explain/` contains rule descriptions and examples.
- `crates/output/src/released_skills.rs` reads the skills that
  `crates/output/build/embed_skills.rs` embeds for the CLI and MCP.
- `crates/output/src/finding_contract.rs`: output-facing issue metadata.
- `crates/output/src/root_envelopes.rs`: root envelope policy.

### Integrations

- `crates/cli/src/doctor/` checks project readiness and renders the report.
- `crates/lsp/src/editor/` manages analysis sessions and editor results.
- `crates/mcp/src/schemas.rs` supplies schema resources.
- `crates/cli/src/report/`: CLI output formats.
- `crates/mcp/src/tools/`: MCP tools and adapters.
- `crates/mcp/src/tools/run_inputs.rs`: the API call of each typed tool, with
  the MCP surface and the environment snapshot of the call.
- `crates/lsp/src/diagnostics/`: diagnostics by issue family.
- `crates/lsp/src/run_inputs.rs`: the translator of the initialization
  options to the run inputs of each project root.
- `crates/napi/src/lib.rs`: Node.js API bindings.
- `editors/vscode/src/`: editor client and commands.
- `crates/engine/src/viz.rs`: command-neutral visualization graph data.
- `crates/cli/src/viz/command.rs` runs the analysis and writes the map.
- `crates/viz/` renders documents in process or over Wire v1.
- `tools/viz-frontend/src/`: browser rendering and interaction.
- `action.yml` and `action/scripts/` run the GitHub Action. The CLI applies
  the changed-file scope and renders job summaries and annotations.
- `ci/gitlab-ci.yml`, `ci/scripts/`: GitLab CI.

## System invariants

- Fallow uses syntactic analysis without the TypeScript compiler.
- Use `FxHashMap` and `FxHashSet` for project collections.
- Re-export chains and workspaces are first-class graph behavior.
- Output is a public contract for agents and integrations.
- Keep analysis logic out of thin LSP and MCP adapters.

See [architecture invariants](../architecture-invariants.md) for dependency and
ownership rules.
