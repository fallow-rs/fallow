# Task context map

Read the rows in order for the task at hand. Skip the listed surfaces unless
the change reaches them. For a large reference, search for the section that
the task needs. Do not read the whole file.

| Task | Read in order | Skip by default |
|---|---|---|
| Understand the codebase | [Repository map](repo-map.md), [architecture invariants](../architecture-invariants.md) | Release and integration docs |
| Implement a feature or fix | Matching `.agents/skills` workflow, [repository map](repo-map.md), relevant nested `AGENTS.md`, [quality gates](quality-gates.md) | Unchanged output and integration lenses |
| Change extraction or analysis | [Repository map](repo-map.md), [detection internals](../reference/detection-internals.md), [extraction internals](../reference/extract-internals.md) when parsing changes, relevant crate `AGENTS.md`, [analyzer authoring](../analyzer-authoring.md), [review routing](review-routing.md) | Site and package docs |
| Change crate boundaries or public APIs | [Architecture invariants](../architecture-invariants.md), [core migration](../fallow-core-migration.md), [backwards compatibility](../backwards-compatibility.md) | Styling validation |
| Change human CLI output | [CLI internals](../reference/cli-internals.md), [review routing](review-routing.md), CLI nested `AGENTS.md` | LSP and editor docs unless behavior is shared |
| Change JSON or CI output | [Output assembly](output-assembly.md), [CLI internals](../reference/cli-internals.md), [backwards compatibility](../backwards-compatibility.md), [review routing](review-routing.md) | Human CLI styling unless output is shared |
| Change LSP, MCP, or editor integration | [Repository map](repo-map.md), matching [LSP internals](../reference/lsp-internals.md), [MCP internals](../reference/mcp-internals.md), or [VS Code internals](../reference/vscode-internals.md), [review routing](review-routing.md) | Unrelated analyzers |
| Change framework plugins | [Plugin internals](../reference/plugin-internals.md), [plugin authoring](../plugin-authoring.md), relevant detection and graph references | Unrelated output formats |
| Change security analysis | [Detection internals](../reference/detection-internals.md), [security agent verification](../security-agent-verification.md), relevant core and security tests, [review routing](review-routing.md) | Editor and cloud surfaces unless output changes |
| Change similar-code analysis | [Similar-code analysis](../similar-code-analysis.md), [repository map](repo-map.md), [detection internals](../reference/detection-internals.md), [MCP internals](../reference/mcp-internals.md) or Node/package references when affected, [review routing](review-routing.md) | Bare analysis, CI gates, LSP, and editor surfaces unless the versioned scope changes |
| Change runtime coverage or licensing | [Repository map](repo-map.md), [architecture invariants](../architecture-invariants.md), `crates/coverage-runner/src/coverage/`, `crates/license/`, `crates/v8-coverage/`, `.github/workflows/protocol-parity.yml` | Unrelated static analyzers |
| Change the coverage-map matcher | `crates/engine/src/health/scoring.rs`, `crates/engine/src/health/scoring_istanbul.rs`, `tests/coverage-producer-corpus/README.md`, [quality gates](quality-gates.md) for `npm run check:coverage-producers` | Coverage ingestion, licensing, and unrelated analyzers |
| Change Node bindings or packaged multicall | [Repository map](repo-map.md), [backwards compatibility](../backwards-compatibility.md), `scripts/contract-surfaces.mjs`, `scripts/check-contract-surfaces.mjs`, `crates/napi/`, `crates/multicall/` | Human CLI styling unless shared |
| Change visualization | [Repository map](repo-map.md), `crates/engine/src/viz.rs`, `crates/cli/src/viz/command.rs`, `crates/viz/src/`, `tools/viz-frontend/src/`, `tools/viz-frontend/package.json`, [review routing](review-routing.md) | Unrelated editor integrations |
| Change GitHub Action or GitLab CI | [Review routing](review-routing.md), action or CI tests | Editor integrations |
| Audit slop or unnecessary maintenance complexity | [Repository map](repo-map.md), `.agents/skills/slop-audit/SKILL.md`, [quality gates](quality-gates.md) | Unrequested metric targets or blanket test deletion |
| Prune stale or enforced rules | `.agents/skills/slop-audit/references/rule-pruning.md`, [knowledge architecture](knowledge-architecture.md) | Analyzer internals, released skills |
| Change docs, skills, or agent routing | [Knowledge architecture](knowledge-architecture.md), [AI tooling](ai-tooling.md), [quality gates](quality-gates.md) | Analyzer internals |
| Prepare a release | [Release procedure](release-procedure.md), [quality gates](quality-gates.md), [release security](release-security.md), [backwards compatibility](../backwards-compatibility.md), changelog and companion-source contracts | Unchanged analyzer internals |
| Triage, start, or leave work on an issue | [Issue status](issue-status.md), matching `.agents/skills` workflow | Analyzer internals |
| Add or move a CI workflow or job | [CI placement](ci-placement.md), `.github/workflows/AGENTS.md`, [release procedure](release-procedure.md) when the release gate changes | Analyzer internals |
| Prepare a commit or push | [Quality gates](quality-gates.md), active workflow skill | Unrelated reference catalogues |
| Change a finding that several commands or surfaces report | [Drift contract](drift-contract.md), [review routing](review-routing.md), [quality gates](quality-gates.md) | Unaffected specialist lenses |
| Review a cross-surface change | [Review routing](review-routing.md), [quality gates](quality-gates.md), affected durable references | Unaffected specialist lenses |

Use live command help and generated contracts for volatile CLI details. Do not
copy full flag or tool catalogues into root routers.
