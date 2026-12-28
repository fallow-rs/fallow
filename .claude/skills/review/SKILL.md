---
name: review
description: Perform Fallow's comprehensive pre-merge review. Use after implementation or when asked to review a branch, pull request, or diff.
---
<!-- Generated from .agents/skills. Do not edit. -->

# Review

This skill owns the one full gate run and the one reviewer pass of an
objective. `implement` runs only focused checks, and `ship` relies on the
pre-push hooks. A small change skips the reviewer pass (see "Size of a
change" in `AGENTS.md`), but it still runs the gates.

1. Read the plan file when it exists, else the request and the pull request
   list of the session report. Read the complete diff against its intended
   base.
2. Run the applicable gates in `docs/development/quality-gates.md`. Commit
   first, and start each gate with `sh scripts/gate-run.sh <command>`. `ship`
   names a gate as passed only when it has a receipt for the pushed commit.
3. Apply the lenses of `docs/development/review-routing.md` yourself. Start a
   separate reviewer only when you built the change in this session and it
   changes a public contract, a security boundary, or analysis results. Give
   that reviewer the diff and the primary source files, not your conclusion.
   `team-assembly` lists the lenses and when each one applies.
4. Review public contracts, all affected output formats, filters, integrations,
   generated surfaces, security boundaries, and companion parity.
5. Check each open item of the PR body against the two groups in
   `CONTRIBUTING.md`. A defect or an unfinished part of the task under
   "Known limits" is a `BLOCK`.
6. For a fix of a wrong result, find its reach and check the exemptions (see
   "Reach evidence for a wrong result" in
   `docs/development/quality-gates.md`). A fix with constructed reach that
   no exemption covers is a `BLOCK`.
   For each new command, flag, config key, environment variable, finding
   rule or MCP tool in the diff, check its demand (see "Demand evidence for
   a new surface" in the same file). A surface with assumed demand, or one
   that a better default or an existing surface makes unnecessary, is a
   `BLOCK`.
7. When runtime behavior changed, run the behavior comparison on public
   projects from `docs/development/quality-gates.md` and explain every
   difference. When the change rejects input that was accepted before, also
   run the full analysis on a rejected input and read every finding, not
   only the diagnostic.
8. Filter reviewer findings before you act on them:
   - trace the call site before you accept a bug claim;
   - drop style preferences and "a different design would also work";
   - check the diff or output that a reviewer cites, not its summary;
   - mark each accepted claim with its proof level.
   Record dismissed findings with a one-line reason in the verification notes.
   More than about five blocks usually means the filter is too weak.
9. Mark each accepted finding as `BLOCK` or not a block. A `BLOCK` stops the
   merge. Other findings go in the verification notes.
10. Fix every block and show the fix with a command or a test. Start a
    reviewer again only when the fix changed the design. Update the
    verification notes.
