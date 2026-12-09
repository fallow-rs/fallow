---
name: rust-review
description: Review Rust code changes in fallow for correctness, performance, cache-friendly design, and project conventions. Use when changes touch Rust crates such as config, types, extract, graph, core, cli, lsp, or mcp.
---
<!-- Generated from .agents/skills. Do not edit. -->

# Rust Review

Apply the lens in `.agents/agents/rust-reviewer.md` and the rules in
`.agents/rules/code-quality.md`.

Read the rule file of each touched crate:

- `.agents/rules/core-crate.md`
- `.agents/rules/extract-crate.md`
- `.agents/rules/graph-crate.md`
- `.agents/rules/cli-crate.md`
- `.agents/rules/lsp-server.md`
- `.agents/rules/mcp-server.md`

[Subsystem checks](references/subsystem-checks.md) lists the checks for glob
matching, extraction regexes, import gates, plugin discovery, project root
rebinding, the attribution surfaces of a new issue type, and plugin fixtures.
Use it when the diff meets the condition of a check.

Report only high-confidence findings, in the output format of the lens.
