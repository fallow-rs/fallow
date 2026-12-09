# Review routing

Apply the review lenses that match the changed paths. Each lens file is a
checklist with its key files. Read the lens files of the matched rows and
apply them in the `review` skill. `team-assembly` says when a separate
reviewer is worth it.

## Path routing

| Changed area | Primary review lens | Lens files |
|---|---|---|
| Crate dependencies, shared protocols, output contracts | Architecture invariants, dependency direction, serialization boundary | [Architecture invariants](../architecture-invariants.md) |
| `crates/config`, `types`, `extract`, `graph`, `core`, `engine` | Rust correctness, accuracy, performance, memory, paths | `rust-review` skill |
| `crates/security` or security analyzers | Candidate precision, evidence safety, catalogue integrity, agent verification | `rust-review` skill, [security agent verification](../security-agent-verification.md) |
| `crates/license`, runtime coverage, public protocol | Offline verification, version parity, privacy, failure modes | `rust-review` skill |
| `crates/napi`, `crates/multicall`, npm packaging | API parity, binary dispatch, generated types, package contents | `rust-review` skill |
| Human CLI output | Scanability, hierarchy, empty states, terminal compatibility | `.agents/agents/cli-output-reviewer.md`, `.agents/rules/cli-crate.md` |
| JSON output | Schema stability, actions, determinism, null versus absent | `.agents/agents/json-output-reviewer.md` |
| SARIF, CodeClimate, compact, Markdown, badge | Specification compliance, severity, stable identifiers, relative paths | `.agents/agents/ci-formats-reviewer.md`, `.agents/rules/testing.md` |
| MCP | Tool contracts, parameters, structured errors, safe actions, timeouts, the hand-written MCP text of the fallow skill (`.agents/skills/fallow/references/mcp.md`) | `.agents/agents/mcp-reviewer.md`, `.agents/rules/mcp-server.md` |
| LSP | Protocol compliance, diagnostics, edits, workspace-root selection, single-root analysis | `.agents/agents/lsp-reviewer.md`, `.agents/rules/lsp-server.md` |
| VS Code | Binary resolution, lifecycle, lazy work, configuration, UX | `.agents/agents/vscode-reviewer.md`, `.agents/rules/vscode-extension.md` |
| GitHub Action, GitLab CI | Shell quoting, tokens, jq, annotations, comments, Code Quality | `.agents/agents/ci-integration-reviewer.md`, `.agents/rules/testing.md`, tests under `action/tests` or `ci/tests` |
| Visualization | Data minimization, browser security, accessibility, large-project behavior | None |
| Release | Version and changelog parity, artifacts, signatures, registries, companion contracts | [Release security](release-security.md) |
| Docs, skills, adapters | Canonical ownership, fresh-clone discovery, drift, privacy | [Knowledge architecture](knowledge-architecture.md) |

Start cross-crate reviews with
[architecture invariants](../architecture-invariants.md). Use
[the repository map](repo-map.md) to locate the producer and every downstream
consumer.

## Review priorities

1. Correctness and false-positive or false-negative risk.
2. Public output and integration contract stability.
3. Shell, token, path, and privacy safety.
4. Cross-platform behavior.
5. Performance in parse, graph, and analysis hot paths.
6. Documentation, generated adapter, and companion-surface parity.

For a change to signal handling, process cleanup, or other timing-sensitive
code, run the `Coverage` workflow on the pull request branch before the merge:
`gh workflow run coverage.yml --ref <branch>`. `Coverage` runs only on `main`,
and its slow instrumented build finds races that the pull request jobs miss.

For a change to a pre-parse guard (`crates/extract/src/nesting.rs`,
`crates/config/src/toml_input.rs`), review the guard against the lexer of the
parser that it protects. A guard that reads strings, comments, escapes, or
regex literals in a different way lets an input pass the guard and then
overflow the parser. Check these items:

- Each token form that can hide a bracket or a `<` from the guard.
- A test for each bypass, plus the original fuzz crash file.
- A run of the matching `fuzz/` target on the crash files.

## Findings

Mark each accepted finding as `BLOCK` or not a block. A `BLOCK` stops the
merge. Report findings first, with paths. Verification output is evidence
only when the command covers the claimed requirement.
