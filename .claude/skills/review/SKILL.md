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
   generated surfaces, security boundaries, and companion parity. Check the
   [defect-class checklist](#defect-class-checklist) below for every trigger
   that the diff touches.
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

## Defect-class checklist

Apply each item whose diff trigger matches the branch. Keep `.github/workflows/ci.yml`
fast and route slow checks to `.github/workflows/release-validation.yml`. When a
CI job is not yet automated, require local proof in the pull request test plan.
See `docs/development/quality-gates.md` ("Defect-class checklist") for details.

1. **Sibling isolation** (bailouts or `Unknown` fallbacks in `crates/extract`, `crates/graph`, `crates/core`, `crates/type-aware`): require a sibling-file isolation test (`ci.yml`).
2. **Gate exit codes and Action wrapper** (CLI exit codes, `--fail-on-*`, `--gate`, `--only-analyses`, `crates/security`, `action/`): require exit `1`, `2`, `8`, `--gate new`, and `bash action/tests/run.sh` nonzero-exit-after-JSON proof (`ci.yml` and `Test GitHub Action`).
3. **Rule-registry matrix** (rule codes, `overrides`, `--fail-on-findings`, baseline save or `prune`): require a true contract for the rule in `crates/engine/src/rule_matrix_tests.rs` (`ci.yml`), and manual proof for a `--production` baseline.
4. **Package-manager layouts** (resolution or companions in `crates/core`, `crates/graph`, `crates/type-aware`, `crates/mutation-runner`, `tools/`): for analysis, require a package shape in `crates/core/tests/integration_test/package_manager_layouts.rs` (`ci.yml`, `unix`-only). For companions, require a case in `npm/fallow/scripts/run-binary.test.js` or the sidecar tests. Require manual proof for catalogs, `bunx --bun`, Yarn Plug'n'Play and Windows.
5. **Smoke corpus and `audit --base` invariance** (`crates/core/src/plugins`, CSS or SFC extraction, `audit` base snapshots, aliases): require `conformance:public-smoke -- --clone --cache-dir` and pnpm monorepo `audit --base` no-op proof (slow checks manual; target: `release-validation.yml`).
6. **Scale and thread counts** (workspace loops, plugin matching, tsconfig resolution, cache sizing, parallelism): keep linear work-count guards, the Nx/Next.js monorepo accuracy test (`monorepo_scaling.rs`), and `crates/cli/tests/integration/scale_and_threads_tests.rs` (`ci.yml`), and require manual 500-package scaling proof when relevant (target: `release-validation.yml`).
7. **Major migration parity** (`crates/cli/src/migrate` or breaking major-version changes): require prior-major vs `fallow migrate v<N>` exit-code parity before each `-rc` (manual; target: `release-validation.yml`).
8. **Mutation-runner cluster rerun** (any fix in `crates/mutation-runner` or `tools/mutation-runner`): rerun with `FALLOW_MUTATION_E2E_REQUIRED=1` and `FALLOW_REQUIRE_BUN=1` (`ci.yml` and `oracle-seeds.yml`; heavy framework matrix manual; target: `release-validation.yml`).
9. **Windows Git Bash gate and multi-step Action cache** (`crates/cli/src/setup_hooks/fallow-gate.sh`, `crates/cli/src/setup_hooks.rs`, `action/` cache): require Windows Git Bash shell tests and multi-step Action shared `.fallow` tests (manual; target: `release-validation.yml`).
