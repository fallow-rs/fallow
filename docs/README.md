# Maintainer documentation

This is the entry point for durable knowledge in the Fallow repository. Use the
[task context map](development/task-context-map.md) to load only what a task
needs.

Public user documentation is authored in
[`fallow-docs`](https://github.com/fallow-rs/docs). The files below are
for contributors and maintainers of the open-source codebase.

## Development foundations

- [Development documentation](development/README.md): routing for shared
  architecture and workflow references.
- [Knowledge architecture](development/knowledge-architecture.md): ownership,
  trust boundaries, synchronization, and promotion policy.
- [AI tooling](development/ai-tooling.md): canonical skills and generated
  adapters for Codex and Claude.
- [Task context map](development/task-context-map.md): ordered reads by task.
- [Output assembly](development/output-assembly.md): the sites that build
  output outside `crates/output`, with a verdict for each.
- [Repository map](development/repo-map.md): crates, pipeline, and subsystem
  hotspots.
- [Quality gates](development/quality-gates.md): local verification and hook
  parity.
- [CI placement](development/ci-placement.md): where each check runs, the
  rule for a new workflow, and the release gate.
- [Review routing](development/review-routing.md): review lenses by changed
  path.
- [Release procedure](development/release-procedure.md): maintainer publication
  steps and the invariants the policy tests assert
- [Release security](development/release-security.md): credential boundaries
  and publication workflow ownership.
- [Dependency updates](development/dependency-updates.md): Dependabot
  auto-merge, the repair workflow, and its setup.
- [Issue status](development/issue-status.md): the meaning of each issue
  status, which skill sets it, and the GraphQL commands.

## Architecture and extension points

- [Architecture overview](architecture.md): pipeline, external interfaces, and
  trust boundaries.
- [Architecture invariants](architecture-invariants.md): crate boundaries,
  dependency direction, and ownership rules.
- [Analyzer authoring](analyzer-authoring.md): adding and registering analyzers.
- [Plugin authoring](plugin-authoring.md): external plugin files and built-in
  extension points.
- [Core migration](fallow-core-migration.md): migration to the engine and API
  layers.
- [Backwards compatibility](backwards-compatibility.md): stable CLI, config, and
  output contracts.
- [Type-aware analysis](type-aware-analysis.md): semantic sidecar
  boundaries, evidence policy, packaging, and corpus validation.
- [Similar-code analysis](similar-code-analysis.md): local semantic discovery,
  inspect and verdict flow, privacy boundary, packaging, and version 1 scope.
- [Mutation testing](mutation-testing.md): the opt-in `fallow mutation`
  command, its safety boundary, exit codes, verdicts, inspect, and config.

- [Shared-state inventory](shared-state-inventory.md): opt-in evidence, limits,
  selection, suppression and cache identity.

## Internal implementation references

- [Implementation references](reference/README.md): subsystem-specific durable
  detail extracted from runtime rules.
- [CLI internals](reference/cli-internals.md): command plumbing, reports, fixes,
  and format-specific invariants.
- [Detection internals](reference/detection-internals.md): extraction, graph,
  and analysis behavior.
- [Extraction internals](reference/extract-internals.md): parser dispatch,
  visitors, component files, and cache-sensitive extraction.
- [LSP internals](reference/lsp-internals.md): diagnostics, code actions, and
  protocol-specific constraints.
- [MCP internals](reference/mcp-internals.md): tool contracts, CLI fallbacks,
  and subprocess behavior.
- [Plugin internals](reference/plugin-internals.md): framework plugin discovery
  and configuration details.
- [VS Code internals](reference/vscode-internals.md): extension architecture,
  binary lifecycle, and editor integration details.

## Verification and operations

- [Drift contract](development/drift-contract.md): rules that keep commands
  and surfaces in agreement, and the harness that checks them.
- [Benchmarking](benchmarking.md): performance measurement and benchmark
  maintenance.
- [Public config corpus](public-config-corpus.md): safe public configuration
  research.
- [Security agent verification](security-agent-verification.md): verification
  of syntactic security candidates.
- [Rule precision](rule-precision.md): the measured precision of each rule,
  its pinned corpus, and the sampling and review method.
- [Security corpus](security-corpus.md): precision and advisory recall of
  `fallow security` on public projects.
- [Fallow compliance](fallow-compliance.md): compliance workflow.
- [Environment variables](environment-variables.md): supported environment
  controls.
- [Telemetry](telemetry.md): opt-in telemetry behavior and privacy.

## Styling validation

- [Styling corpus smoke](styling-corpus-smoke.md): corpus-wide styling checks.
- [Styling PR smoke](styling-pr-smoke.md): pull-request validation.
- [Styling release matrix](styling-release-matrix.md): release coverage across
  styling surfaces.

## Placement rule

Store stable facts, architecture, and operating procedures under `docs/`.
Store repeatable agent workflows under `.agents/skills/`. Keep `AGENTS.md` and
`CLAUDE.md` as compact routers. Workflow scratch state belongs in the ignored
`.plans/` directory and must not become a second documentation tree.
