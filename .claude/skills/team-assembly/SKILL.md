---
name: team-assembly
description: Select the minimum complete reviewer team for a Fallow change based on touched paths, contracts, integrations, and risk. Use when assembling reviewers for a pre-merge review.
---
<!-- Generated from .agents/skills. Do not edit. -->

# Assemble reviewers

Each file under `.agents/agents/` is a review lens: a checklist with its key
files. Pick the lenses that the change reaches. This list is a menu, not a
required set.

| Lens | Use when the change touches |
|---|---|
| `rust-reviewer` | Rust code in any crate |
| `cli-output-reviewer` | Human CLI output, colors, or terminal layout |
| `json-output-reviewer` | JSON output, `actions` arrays, or the output schema |
| `ci-formats-reviewer` | SARIF, CodeClimate, compact, Markdown, or badge output |
| `ci-integration-reviewer` | `action/`, `action.yml`, or `ci/` (GitHub Action, GitLab CI) |
| `lsp-reviewer` | `crates/lsp` or behavior that an editor sees through LSP |
| `mcp-reviewer` | `crates/mcp` or the MCP tool contract |
| `vscode-reviewer` | `editors/vscode` |
| `user-panel` | A user-facing design decision (see `panel-review`) |

1. Read the current diff and `docs/development/review-routing.md`.
2. Map touched paths and behavioral effects to lenses. Add a lens for each
   downstream consumer when a contract changes, not only for the changed
   files.
3. Apply the lenses yourself by default. Start a separate reviewer only for
   the condition in `review` step 3. Give that reviewer the diff, the plan,
   and the primary source files, not your conclusion.
4. A reviewer reports findings. The coordinator rules on each finding with
   the filter of `review` step 7. A majority of approvals does not outweigh
   a demonstrated defect.
