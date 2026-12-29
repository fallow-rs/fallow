# Common Workflows

Command recipes for day-to-day Fallow analysis, triage, testing, and migration. Run `fallow <command> --help` for the full flag list.

## Default Gates: Single-Pass and Changed-Scope

```bash
# Full-project gate (runs dead code, architecture, duplication, and health in one pass)
fallow --format json --quiet

# Changed-scope gate for PRs, pre-commit hooks, and coding agents
fallow audit --format json --quiet --base main
```

Use bare `fallow` for full-project CI gates instead of chaining `fallow dead-code`, `fallow duplication`, `fallow health`, and `fallow architecture` in sequence, so Fallow parses and builds the module graph once. Use `fallow audit` for pull requests, pre-commit hooks, and agent gates. Reach for a dedicated subcommand only when you need a targeted report or a command-specific flag (such as `fallow flags`, `fallow security`, or `fallow health --score`).

## Dead Code, Exports, and Tracing

### Audit a project for cleanup opportunities

```bash
fallow dead-code --format json --quiet
```

Parse the JSON output. The `findings` array holds one row for each finding. `rule` names the rule (`unused-file`, `unused-export`, `unused-dependency`, etc.), `location` gives the source, and `details` holds the rule fields. `summary.by_rule` gives the count for each rule, and `total_findings` gives the total. Each row includes an `actions` array with structured fix suggestions (action type, `auto_fixable` flag, description, and optional suppression comment). For dependency findings, a non-empty `details.used_in_workspaces` array means the package is imported elsewhere in the monorepo; treat it as a workspace placement finding and do not auto-remove it.

### Find only unused exports

```bash
fallow dead-code --format json --quiet --only-rules unused-export
```

### Production-only analysis

```bash
fallow dead-code --format json --quiet --production
```

Excludes test/dev files (`*.test.*`, `*.spec.*`, `*.stories.*`) and analyzes only production scripts.

### Catch typos in entry file exports

```bash
fallow dead-code --format json --quiet --include-entry-exports
```

Reports unused exports in entry files (`package.json` `main`/`exports`, framework pages). By default, exports in entry files are assumed externally consumed. This flag catches typos like `meatdata` instead of `metadata`.

### Review constant parameters

```bash
fallow dead-code --only-rules constant-parameter --production --format json --quiet
```

The opt-in rule reports a parameter that each visible call passes the same value, an optional parameter that no call passes, or a defaulted identifier parameter where each visible call passes a defined value; read [the triage order](patterns.md#constant-parameters) before a change.

### Debug why something is flagged

```bash
fallow dead-code --format json --quiet --trace src/utils.ts:myFunction   # trace an export's usage chain
fallow dead-code --format json --quiet --trace-file src/utils.ts        # trace all edges for a file
fallow dead-code --format json --quiet --trace-dependency lodash        # trace where a dependency is used
```

## PR Review and Walkthroughs

### Check if a PR introduces quality risk

```bash
fallow audit --format json --quiet --base main
```

Returns a pass/warn/fail verdict for findings introduced by the PR. Only analyzes files changed since the `main` branch.

### Review a change and let Fallow check the verdict

```bash
review="${TMPDIR:-/tmp}"
fallow audit --format json --quiet                                                    # 1. gate the change
fallow audit --walkthrough-guide --format json --quiet > "$review/fallow-guide.json"  # 2. read the guide
fallow audit --walkthrough-file "$review/fallow-judgment.json" --format json --quiet  # 4. fallow checks the judgment
```

Step 3 is your review. Read `digest.decisions.decisions[].signal_id` and `change_anchors[].change_anchor` in the guide, then write `fallow-judgment.json` in the same folder:

```json
{
  "graph_snapshot_hash": "<copy from the guide>",
  "judgments": [
    { "signal_id": "<copy from digest.decisions.decisions[].signal_id>", "framing": "Callers keep their imports.", "action": "fyi" },
    { "change_anchor": "<copy from change_anchors[].change_anchor>", "framing": "unusedHelper has no caller.", "action": "address" }
  ]
}
```

Fallow validates the judgment against the live graph. It rejects an id that it did not emit. It refuses the whole file as `stale` when the hash no longer matches. Report only the `accepted` judgments. Keep the guide outside the project: a new file in the tree changes the hash. Do not create `.fallow/` for it, because a folder that you create has no ignore file. On `stale: true`, fetch the guide again.

## Mutation Testing

```bash
fallow mutation --plan --base main --format json --quiet   # the plan: runs no code
fallow mutation --base main --format json --quiet          # the run: executes the project tests
fallow mutation tasks --format json --quiet                # the open mutants: runs no code
fallow mutation inspect <mutant_id> --format json --quiet  # one mutant: runs no code
fallow mutation --recheck --format json --quiet            # after new tests: runs only the open mutants
```

Start the run when the user asks for better tests or for mutation testing. In every other task, show the plan and ask. A run exits 2 on uncommitted files: pass `--allow-dirty`, and do not commit for the user. A `survived` mutant is a code change that no test detects. Write a behavior test for each one that a caller can observe, then recheck. In a task, `covering_tests` gives the test files with the most covering tests first. `recheck` is the command that runs only that mutant again. Do not write a test that only pins an implementation detail, and do not pass `--allow-side-effects` unless the user asks. The runners are Vitest, `node:test`, and `bun test`. The Fallow plugin has a `fallow-mutation` skill with the full method.

## Duplication and Feature Flags

### Find code duplication

`rules.code-duplication` defaults to `warn`. Each group uses the highest severity of its files. The `duplication-findings` gate counts groups at `error` after the baseline and suppressions. Use `--fail-on-findings` to promote warnings.

If the rule is `off` or excluded, Fallow hides its findings, and the findings gate and any configured threshold gate report `skipped`. Audit uses `introduced-clone-group` for its verdict. The rule does not change audit, the health score, or `--trace`. Use `duplication.ignore` to exclude files from detection.

```bash
fallow duplication --format json --quiet
fallow duplication --format json --quiet --mode structural
```

The default `exact` mode matches AST tokens. Use `structural` to allow consistent local renames. Use `loose` to normalize API names and literals too.

### Detect feature flag patterns

```bash
fallow flags --format json --quiet
fallow flags --format json --quiet --top 20
fallow flags --retirement --format json --quiet
```

The report lists flag gates with their locations and confidence; `--retirement` ranks flags that a person can remove ([retirement reasons, vendor state and gates](patterns.md#feature-flag-retirement)).

## Health, Ownership, and Security

### Surface security candidates for verification

```bash
fallow security --format json --quiet
fallow security --format json --quiet --surface
# Pre-commit gate: review-required (exit 8) only on NEW candidates in changed lines
git diff --cached --unified=0 | fallow security --gate new --diff-stdin --candidates --format json --quiet
```

These are unverified candidates, not confirmed vulnerabilities; an agent must verify trace, reachability, and evidence before editing. `--surface` adds a top-level `attack_surface[]` inventory for a verifier. The gate modes are `new` (candidates introduced on changed lines) and `newly-reachable` (candidates that became reachable from entry points, which needs `--changed-since <ref>`); there is no `all` mode by design. The gate fails with exit 8, distinct from the standard exit ladder. Without `--candidates` or `security.candidates`, the gate exits 2 when the v4 defaults hide all findings that fail it.

### Find untested runtime-reachable code (coverage gaps)

```bash
fallow health --format json --quiet --coverage-gaps
```

Reports `untested-file` and `untested-export` findings: runtime-reachable code with no dependency path from any discovered test root. Opt-in and requires the full analysis pipeline.

### Find complexity hotspots, owners, and refactoring targets

```bash
# Files that are both complex and frequently changing (needs a git repo)
fallow health --format json --quiet --hotspots
# Add ownership signals (bus factor, declared CODEOWNERS owner, drift)
fallow health --format json --quiet --hotspots --ownership
# Ranked refactoring targets (complexity + coupling + churn + dead code)
fallow health --format json --quiet --targets
# Partition the report per team or package
fallow health --format json --quiet --hotspots --group-by owner
```

`--ownership` implies `--hotspots` and `--effort` implies `--targets`. The global `--group-by` accepts `owner`, `directory`, `package`, or `section` (the `section` mode reads GitLab CODEOWNERS `[Section]` headers). Hotspots and ownership require a git repository.

### Track per-team code health over time (CODEOWNERS)

```bash
# Per-team letter grade + 0-100 score, complexity density, and ownership resolved
# from .github/CODEOWNERS, plus a snapshot for trend tracking. The CODEOWNERS resolver,
# per-owner aggregation, and the graded health formula are all built in - do not
# reimplement owner matching or a scoring formula in a wrapper script.
fallow health --format json --quiet --group-by owner --score --ownership --save-snapshot .fallow/snapshot.json
# Narrow the run to the packages a set of teams owns:
fallow health --format json --quiet --group-by owner --score --workspace 'packages/*'
```

The built-in resolver partitions every metric by CODEOWNERS team and grades each team with `--score`, so do not write a wrapper script for it ([output fields and the path-alias caveat](patterns.md#per-owner-health)).

### Explain why a complex function scored high

```bash
fallow health --format json --quiet --complexity --complexity-breakdown
```

Adds a per-decision-point `contributions[]` array to every complexity finding (each `if`, `else-if`, loop, boolean operator, and `case` with its source line and cyclomatic/cognitive weight), so you can pinpoint the exact refactor target.

## Scoping, Baselines, and Type-Aware Analysis

### Analyze specific workspaces

```bash
fallow dead-code --format json --quiet --workspace my-package                # single package (lists: web,admin)
fallow dead-code --format json --quiet --workspace 'apps/*,!apps/legacy'    # glob + !-exclude
fallow dead-code --format json --quiet --changed-workspaces origin/main     # CI: only workspaces changed since the ref
```

Scopes output while keeping the full cross-workspace graph. Patterns are tested against both the package name and the workspace path relative to the repository root; either match counts. `--changed-workspaces <REF>` derives the set from `git diff` (mutually exclusive with `--workspace`); a missing ref or non-git directory exits 2 rather than falling back to full scope.

### Scope to specific files (lint-staged)

```bash
fallow dead-code --format json --quiet --file src/utils.ts --file src/helpers.ts
```

Only reports findings in the specified files. Project-wide dependency findings are suppressed. Warns on non-existent paths.

### Gate CI on regressions (baselines)

```bash
# 1. Save the current finding counts as a regression baseline (--report-only exits 0 on an existing backlog)
fallow dead-code --format json --quiet --report-only --save-regression-baseline counts.json
# 2. In CI: fail only if findings increase beyond tolerance
fallow dead-code --format json --quiet --regression-baseline counts.json --fail-on-regression --no-findings-gate --tolerance 0
# Compare finding identities to detect new findings
fallow dead-code --format json --quiet --report-only --save-baseline fallow-baselines/dead-code.json
fallow dead-code --format json --quiet --baseline fallow-baselines/dead-code.json
```

Commit the baseline file. Do not save it in `.fallow/`: Fallow tells Git to ignore that cache directory, so the baseline is not committed and `fallow` prints a warning.

The regression flags gate on counts, and `--save-baseline` / `--baseline` gate on finding identity ([which commands take which flags](patterns.md#baseline-flags)).

### Use exact TypeScript evidence for cleanup or refactoring

```bash
fallow setup type-aware status --format json --quiet
fallow dead-code --only-rules unused-class-member --type-aware --format json --quiet
fallow fix --type-aware --dry-run --format json --quiet
fallow dead-code --type-aware --trace src/api.ts:Client --format json --quiet
fallow dead-code --type-aware --symbol-impact src/api.ts:Client --format json --quiet
fallow health --type-aware --type-coupling --format json --quiet
```

The `fallow-type-aware` companion installs on demand (`npm install --save-dev fallow-type-aware@<fallow version>`) and must match the installed Fallow version. Semantic results expose completeness, per-candidate decisions, and omissions. `confirmed-used` and `contract-preserved` remove syntactic false positives. `confirmed-no-static-references` retains the finding and enables a guarded class-member fix only when every owning project is complete. Partial, unavailable, dynamic, decorated, overloaded, and externally uncertain cases keep the original finding.

## Project Structure, Impact, and Migration

### Discover project structure and explain rules

```bash
fallow project info --entry-points --format json --quiet
fallow project info --plugins --format json --quiet
fallow explain unused-export --format json
fallow explain code-duplication
```

Read `plugins.count` in `fallow schema` when the exact registry size matters. `fallow explain <rule>` accepts canonical kebab-case codes or their `fallow/`-prefixed form without running analysis, returning rationale, example, fix guidance, and docs URL.

### Show what Fallow has surfaced over time (Impact)

```bash
# Enable once (local-only, opt-in, never uploads, never affects exit codes)
fallow project impact enable
# Read the value report: surfacing count, trend, pre-commit containment
fallow project impact --format json --quiet
# Render one path-free line for a shell or editor status surface
fallow project impact statusline
```

`fallow project impact enable` is a one-time action that the user owns; the other lines only read ([storage and trend rules](patterns.md#impact-history)).

### Upgrade a v3 project

Run `fallow migrate v4 --format json --quiet` to preview the edits. Review `changes` and `notes` before you add `--write`. The plan covers config keys, baselines, suppression comments, workspace scripts, and CI files. Check each manual replacement at the reported path and line. For a count baseline at a custom path, pass `--regression-baseline ci/counts.json` to both commands. Keep the saved counts when you upgrade. For a saved baseline that only a command option names, repeat both commands with `--baseline <path>`.

A removed selection flag exits with code 2. Use the replacement in the error. For several rules on the same command, combine the codes in one list, for example `fallow dead-code --only-rules unused-export,unused-type`.

### Migrate from Knip, jscpd or Stylelint

```bash
fallow migrate --dry-run   # preview
fallow migrate             # apply; mirrors the source extension (knip.jsonc -> .fallowrc.jsonc); --jsonc / --toml force a format
```

Fallow detects [config files and `package.json` settings](cli/migrate.md#detected-source-configs) for Knip, jscpd and Stylelint. Check the warnings for skipped files and settings.

### Initialize a new config

```bash
fallow init              # creates .fallowrc.json, adds .fallow/ to .gitignore (--toml for fallow.toml)
fallow init --agents     # scaffolds a starter AGENTS.md prefilled from detected project info (never overwrites)
fallow setup hooks install --target git   # pre-commit gate: audits the staged index (fallow audit --staged)
```
