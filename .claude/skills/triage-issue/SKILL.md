---
name: triage-issue
description: Triage a GitHub issue against the current fallow codebase and determine validity, priority, scope, and likely implementation shape. Use when the user asks to triage an issue, assess a bug report, or evaluate an enhancement request.
---
<!-- Generated from .agents/skills. Do not edit. -->

# Triage Issue

Use the GitHub connector and local repo inspection together.

Workflow:
1. Fetch the issue and comments.
2. Reproduce the report on a binary built from current `main` before you
   judge it. A report against an older release can be fixed already.
3. Inspect the relevant code paths locally.
4. Determine whether the issue is valid, overstated, underspecified, or already covered.
5. Recommend priority and whether the issue should be kept, split, narrowed, or closed.
   For a wrong result, record its reach as `observed` or `constructed`, and
   check the exemptions (see "Reach evidence for a wrong result" in
   `docs/development/quality-gates.md`). Recommend `Not planned` for a
   constructed issue that no exemption covers. Step 8 decides whether you
   may set that status.
   For an enhancement, separate the result that the reporter needs from the
   surface that they propose. Recommend the first option that gives the
   result (see "Demand evidence for a new surface" in
   `docs/development/quality-gates.md`). When the issue does not show the
   need, draft a question to the reporter.
6. Give acceptance criteria tied to the current codebase.
7. Add the `type:agent-ux` label when a coding agent misread the fallow
   output, a flag, the docs or an MCP tool result. The issue form field
   "How did you run fallow?" often shows this. Name the unclear part of the
   contract in the acceptance criteria.
8. Set the issue status: `Todo` or `Backlog` for an open issue, and
   `Not planned` or `Duplicate` when you close it. Do not set
   `In progress` or `In review`, and do not change an issue that already
   has one of them: a linked pull request or another owner set it.
   `docs/development/issue-status.md` gives
   the meaning of each status and the commands.

Give each claim about cause or history one confidence level:
- direct: you ran it, or the source shows it;
- supported: two independent sources agree;
- inferred: it follows from the evidence, but nothing shows it;
- speculative: plausible, with no evidence;
- unknown.

Write "because" only with a source: a `file:line`, a commit, or command
output. Code does not prove the intent of its author.

When useful, pull in:
- `rust-review`
- `panel-review`
- `team-assembly`

Always cite local file references for implementation claims.
