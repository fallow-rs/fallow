---
name: debug-false-positive
description: Diagnose and fix a Fallow false positive or false negative through extraction, resolution, graph, analysis, reporting, and real-consumer verification. Use when investigating a reported false positive or false negative.
---
<!-- Generated from .agents/skills. Do not edit. -->

# Debug a false result

1. Reproduce on current `main` with `--format json --quiet`. Save one command
   that shows the wrong result. Change no code before this command exists.
   After a restart or an update, clear the `.fallow/` cache first.
   The result needs observed reach: a user report or a public real project
   shows it. Stop when only a generated or hand-written fixture shows it and
   no exemption covers it (see "Reach evidence for a wrong result" in
   `docs/development/quality-gates.md`).
2. Reduce to a minimal fixture without losing the behavior.
3. State the suspected cause before each probe, and choose a probe that can
   disprove it.
4. Trace the finding through extract, resolve, graph, reachability, analysis,
   suppression, filters, and report assembly.
5. Fix the earliest incorrect layer. Fix the pattern, not the instance (see
   test evidence in `docs/development/quality-gates.md`). After 3 failed
   fixes, stop and write down the premise that they share. Question that
   premise before a fourth fix.
6. Prove the fix with a test that fails without it. Commit that test only when
   it clears the keep bar in `docs/development/quality-gates.md`.
7. Run the fixed binary on a real consumer project with a cleared `.fallow/`
   cache and compare old versus new output. A debug build
   (`cargo build -p fallow-cli`) is enough for this comparison. A release
   build adds a slow LTO link and gives the same findings. When the fix
   changes extracted or graph facts, also run
   `node scripts/compare-binaries.mjs --cache-replay --base-ref <merge base> --project <dir>`,
   with the merge base of the branch and its target branch. A `STALE` line
   often means that the fix needs a new cache version.
8. Run `review` with the affected surface reviewers.

Do not tune expected output around one fixture when the semantic model requires
a broader correction.
