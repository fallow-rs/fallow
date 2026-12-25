---
name: sweep
description: Audit the current Fallow session for missed work, incomplete verification, stale documentation, companion drift, or cleanup before final completion. Use when finishing a Fallow objective as its final step.
---
<!-- Generated from .agents/skills. Do not edit. -->

# Sweep

In this repository, use this sweep instead of a general sweep workflow. Run it
at the end of every objective, without a prompt from the maintainer.

1. Re-read the user's full request, the plan file (when it exists), the
   diff, and live pull-request state. Without a plan file, the issue and
   pull request lists of steps 6 and 7 come from the session report (see
   "Size of a change" in `AGENTS.md`).
2. Map every acceptance criterion to authoritative evidence.
3. Check for missed consumers, output formats, filters, docs, skills, schemas,
   CI scripts, companion repositories, and private/public boundaries.
4. Re-run any weak or stale verification.
5. Fix each in-scope omission now. A fix after the merge is a new pull
   request: send it through `review` and `ship`, and add it to the list of
   step 7. Sort each separate open item into the two groups of
   `CONTRIBUTING.md`. Drop speculative improvement ideas and minor nits with
   no known need instead of opening an issue or adding a PR note. Track each
   item of needed work:
   - in a `fallow-rs` repository, open a GitHub issue only for work that is
     known to be needed. A wrong result needs observed reach (see "Reach
     evidence for a wrong result" in `docs/development/quality-gates.md`). Write it for the maintainer as the reader, not about
     them. Put an open decision for the maintainer in the final report, with
     a recommended answer, and open no issue for it;
   - do not propose to move release-only checks (the full Windows suite,
     arm64, the drift harness) into pull-request CI. They run only in
     release validation on purpose;
   - before you create a public issue, check the body against the publication
     boundaries in `AGENTS.md`. Put private context in the private repository;
   - for a repository outside `fallow-rs`, write a draft issue in the final
     report. The maintainer posts it.
   Link each issue or draft in the final report. A note in `.plans/`, in
   `/tmp`, or in the chat does not track a follow-up. Give each new
   `fallow-rs/fallow` issue a status, `Todo` or `Backlog`, as
   `triage-issue` does.
6. Check the status of each issue in the list of step 1 (see
   `docs/development/issue-status.md`). An open issue that stays
   `In progress` or `In review` with no open pull request of any author
   goes back to `Todo` or `Backlog`. This happens after a partial fix with
   `Refs #N`, and after a pull request closes without a merge. Do not
   change an issue that another owner works on.
7. Check each pull request in the list of step 1 with
   `gh pr view <url> --json state,mergeCommit,baseRefName`. When the merged-commit wait
   of `ship` already confirmed green CI for a merge commit in this session,
   and that wait ran without `--min-checks`, use that result.
   For each other merge commit, run
   `node scripts/ship-wait-checks.mjs --commit <sha> --follow <base branch>` (for a
   companion repository, use the commands of the ship skill). Each pull
   request is merged with green merged-commit CI, or goes in the report as
   blocked, with the blocker and the next action. Armed auto-merge does not
   pass this check.
8. Verify branches, worktrees, temporary worktrees, and generated artifacts are
   clean. When the final status is `DONE` and `.plans/<task>.md` lists no
   open item, delete `.plans/<task>.md` and `.plans/<task>/`. Keep both for
   a `BLOCKED` or `RUNNING` status.
9. List the lessons of the task: corrections, failures that cost time, and
   skipped steps. Keep a lesson only when all four filters pass:
   - it stays true after paths, versions, and counts change;
   - it changes a future decision, not only the amount of text to read;
   - no skill or doc covers it yet (sharpen a weak rule, do not copy it);
   - it belongs to a skill, doc, or surface that this task used.
10. Store each kept lesson in the strongest form: a type or schema, then a
    lint, test, or CI check, then a script. Write text only when none fits.
