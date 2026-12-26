# `health`: Function Complexity and File Health Analysis

Analyzes function complexity across the project using cyclomatic and cognitive complexity metrics. By default all sections are included (health score, complexity findings, file scores, hotspots, and refactoring targets). Use `--complexity`, `--file-scores`, `--hotspots`, `--targets`, or `--score` to show only specific sections.

Angular templates contribute synthetic `<template>` complexity findings whenever they use `@if`/`@for`/`@switch`/`@case`/`@defer (when ...)`/`@let` blocks, legacy structural directives (`*ngIf`, `*ngFor`), bound attributes (`[x]`, `(x)`, `bind-x`, `on-x`), or `{{ }}` interpolations. Both standalone external `.html` files referenced via `templateUrl` AND inline `@Component({ template: \`...\` })` literals are scanned. Inline-template findings anchor at the host `.ts` file's `@Component` decorator line and emit a `suppress-line` action with `// fallow-ignore-next-line complexity` (place the comment directly above the `@Component` decorator). External-template findings emit a `suppress-file` action with `<!-- fallow-ignore-file complexity -->` (place at the top of the `.html` file; HTML cannot express line-level comments). Tagged template literals containing `${...}` interpolations and `template:` properties bound to a variable are skipped (out of scope for the first cut). Vue, Svelte, and Astro single-file components contribute synthetic `<template>` findings too, each scored against its own control-flow vocabulary; those findings emit a `suppress-line` action with the markup comment `<!-- fallow-ignore-next-line complexity -->` placed on the line immediately above the reported line (`placement: "above-template-anchor-line"`), because the synthetic template unit anchors at its first contributing construct rather than the top of the file.

## Flags

<!-- generated:flags:health:start -->
| Flag | Type | Default | Description |
|---|---|---|---|
| `--only-rules` | `string` | - | Report only these rules or groups (comma-separated, repeatable). An empty list reports nothing. Use a report rule code or a group. Valid names: complexity, coverage-gaps, suppressions, high-cyclomatic-complexity, high-cognitive-complexity, high-crap-score, long-file, untested-file, untested-export, css-token-drift, css-duplicate-block, css-selector-complexity, css-dead-surface, css-broken-reference, invalid-threshold-override. |
| `--skip-rules` | `string` | - | Exclude these rules or groups (comma-separated, repeatable). Use a report rule code or a group. Valid names: complexity, coverage-gaps, suppressions, high-cyclomatic-complexity, high-cognitive-complexity, high-crap-score, long-file, untested-file, untested-export, css-token-drift, css-duplicate-block, css-selector-complexity, css-dead-surface, css-broken-reference, invalid-threshold-override. |
| `--max-cyclomatic` | `string` | - | Maximum cyclomatic complexity threshold (overrides the config file) |
| `--max-cognitive` | `string` | - | Maximum cognitive complexity threshold (overrides the config file) |
| `--max-crap` | `string` | - | Maximum CRAP score threshold (overrides the config file; default: 30.0). Functions at or above this score are reported with complexity findings; pair with `--coverage` for measured scores. Without coverage data, fallow estimates the coverage of each function from the test reachability in the module graph. |
| `--max-file-lines` | `string` | - | Maximum physical lines per file (overrides `health.maxFileLines`; default: `0`, off). Longer files are reported as complexity findings with `exceeded: "file_lines"` |
| `--complexity` | `bool` | `false` | Show only complexity findings for functions exceeding thresholds. By default all sections are shown |
| `--complexity-breakdown` | `bool` | `false` | Include per-decision-point complexity weights (`contributions[]`) on each complexity finding in `--format json` output. Lists each construct (`if`, `else if`, loop, boolean operator) and its cyclomatic and cognitive weight. Used by the VS Code inline breakdown; off by default to keep output small |
| `--top` | `string` | - | List only the N most complex functions, file scores, hotspots and refactoring targets. Never changes the exit code |
| `--sort` | `severity\|cyclomatic\|cognitive\|lines` | `cyclomatic` | Sort complexity findings by `cyclomatic` (default), `cognitive`, `lines`, or `severity` |
| `--file-scores` | `bool` | `false` | Show only per-file health scores (fan-in, fan-out, dead-code ratio, and maintainability index), sorted by lowest maintainability index and highest CRAP risk first. `--sort` and `--baseline` apply to complexity findings only, not file scores |
| `--coverage-gaps` | `bool` | `false` | Show only static test coverage gaps: runtime files and exports with no import path from any test entry point |
| `--shallow-directories` | `bool` | `false` | Show only shallow directories whose public interface is as large as their internals. Advisory only; does not affect the health score |
| `--hotspots` | `bool` | `false` | Show only hotspots: files that are both complex and frequently changed in Git history. Requires a Git repository |
| `--ownership` | `bool` | `false` | Include ownership metrics on hotspot entries: bus factor, contributor count, CODEOWNERS owner, and ownership drift. Implies `--hotspots` and requires a Git repository. In JSON output, a hotspot can get the actions `low-bus-factor`, `unowned-hotspot` and `ownership-drift`. |
| `--ownership-emails` | `raw\|handle\|anonymized` | - | Privacy mode for author emails with `--ownership` (default: `handle`, local part only). Use `raw` for full addresses or `anonymized` for non-reversible pseudonyms. Implies `--ownership`. Set the default in `health.ownership.emailMode` |
| `--targets` | `bool` | `false` | Show only ranked refactoring targets based on complexity, coupling, churn, and dead-code signals. In JSON output, the `evidence` object of a target can hold `direct_callers[]` and `clone_siblings[]`. A clone sibling has a `dup:` fingerprint for `fallow duplication --trace`. |
| `--type-coupling` | `bool` | `false` | Show advisory public-signature type coupling between local modules. Requires type-aware analysis and does not affect the health score |
| `--css` | `bool` | `false` | Include structural CSS metrics: specificity hotspots, `!important` density, complex selectors, deep nesting, and cleanup candidates. Standard CSS is parsed structurally; Sass and Less files are scanned conservatively. The analysis also gives `styling_health`, an A to F grade of the CSS. This grade is separate from the health score and never changes the exit code. |
| `--effort` | `low\|medium\|high` | - | Filter refactoring targets by effort level (`low`, `medium`, or `high`). Implies `--targets` |
| `--score` | `bool` | `false` | Show only the project health score (0 to 100) and letter grade (A to F). Included by default when no section flags are set. Plain `--score` leaves out the hotspot penalty, so it does not read the Git history. Add `--hotspots` or `--targets` to include the penalty. `--save-snapshot` and `--trend` always include it. |
| `--min-score` | `string` | - | Fail if the health score is below this threshold (0 to 100). Implies `--score` and adds the score gate alongside the findings gate (or `--min-severity` if also set). Pass `--report-only` to report without failing, or use `fallow audit --gate new-only` to gate only newly introduced complexity. |
| `--min-severity` | `moderate\|high\|critical` | - | Fail only on findings at or above this severity (for example `--min-severity critical` to ignore moderate and high findings). Combines with `--min-score` (fails if either gate trips). Rules set to `warn` never fail the run regardless of severity |
| `--fail-on-stale-threshold-override` | `no-match\|stale` | - | Fail when a `health.thresholdOverrides` entry is out of date. `no-match` (the default value) fails on an entry that matches no analyzed file or function. `stale` also fails on an entry that changes no result for one of its threshold dimensions. Write the value with `=`, for example `--fail-on-stale-threshold-override=stale`. The `stale-threshold-override` entry of `gate_outcomes` reports the result. A run that analyzes part of the project (`--changed-since`, `--workspace`, a diff, or production mode) skips the gate. Also configurable via `health.failOnStaleThresholdOverride`. |
| `--no-fail-on-stale-threshold-override` | `bool` | `false` | Turn the stale-threshold-override gate off for this run, also when the config sets `health.failOnStaleThresholdOverride` |
| `--churn-file` | `string` | - | Import change history from a `fallow-churn/v1` file for hotspots, ownership and targets |
| `--since` | `string` | - | Git history for hotspots, change coupling and dispersion (default: `12m`). Accepts durations (`6m`, `90d`, `1y`, `2w`) or ISO dates (`2025-06-01`). Has no effect with `--churn-file`. |
| `--min-commits` | `string` | - | Minimum number of commits for a file to appear in hotspot rankings (default: 3) |
| `--save-snapshot` | `string` | - | Save a health snapshot for trend tracking. Defaults to `.fallow/snapshots/{timestamp}.json` (adding `-2`, `-3` on collisions), or writes to a given path inside the project root, its Git work tree, the CI workspace, or a temp directory. Forces file-score, hotspot, and health-score computation |
| `--trend` | `bool` | `false` | Compare current metrics against the most recent saved snapshot in `.fallow/snapshots/`. Implies `--score` |
| `--trend-from` | `string` | - | Compare current metrics against a specific snapshot file instead of the newest file in `.fallow/snapshots/`. Useful for restoring a baseline from external storage in CI. With `--group-by`, compares matching group keys if the snapshot uses the same grouping. Implies `--trend` |
| `--coverage` | `string` | - | Path to Istanbul (`coverage-final.json` or its directory) or raw V8 coverage (`NODE_V8_COVERAGE` directory or single JSON file) for measured per-function CRAP scores. Also configurable via `FALLOW_COVERAGE`. Transpiled V8 scripts map back to source files via embedded source maps; scripts that differ from disk without a source map keep estimated coverage. Use `--coverage-root` if coverage was generated in another checkout path (CI or Docker). Affects CRAP scores only, not `--coverage-gaps`. A relative path resolves against `--root`. Without this flag, fallow reads `FALLOW_COVERAGE`, then `health.coverage`, then looks for coverage files in the project. |
| `--coverage-root` | `string` | - | Absolute path prefix to strip from coverage file paths before joining with the project root. Use this if coverage was generated in another environment (for example `--coverage-root /home/runner/work/myapp`) |
| `--crap-coverage` | `estimate\|measured` | - | Which coverage evidence can raise a CRAP finding when a coverage map is loaded (overrides `health.crapCoverage`; default: `estimate`). With `measured`, a function that the map does not match gets no CRAP finding, and the JSON report lists it in `crap_unmatched`. Without a coverage map, this flag has no effect |
| `--fail-on-unmatched-coverage` | `bool` | `false` | Fail when the coverage map does not match a function whose estimated CRAP score reaches `--max-crap`, or when no coverage map is loaded. Also configurable via `health.failOnUnmatchedCoverage` |
| `--runtime-coverage` | `string` | - | File or directory containing runtime coverage input (a V8 coverage directory, a single V8 JSON file, or an Istanbul `coverage-final.json`). A single local capture is free; continuous or multi-capture monitoring requires a license (see `fallow license`) |
| `--mutation-report` | `string` | - | Path to a saved `fallow mutation --format json` report (such as `.fallow/mutation/last-report.json`). Displays each complexity finding's mutation score next to its CRAP score without changing CRAP or the health score. Skips files modified since the mutation run and runs no tests |
| `--min-invocations-hot` | `string` | `100` | Minimum invocation count to classify a function as a hot path. Applies only with `--runtime-coverage` |
| `--min-observation-volume` | `string` | - | Minimum total trace volume required before runtime coverage reports high-confidence `safe_to_delete` or `review_required` verdicts (default 5000). Below this volume, confidence is capped at `medium` to avoid overconfident verdicts on low-traffic services |
| `--low-traffic-threshold` | `string` | - | Fraction of total traces below which an invoked function is classified as `low_traffic` instead of `active`, as a decimal (default 0.001, or 0.1%) |

Common global flags for this command: [`--format`](global-flags.md), [`--quiet`](global-flags.md), [`--changed-since`](global-flags.md), [`--workspace`](global-flags.md), [`--group-by`](global-flags.md), [`--baseline`](global-flags.md), [`--baseline-mode`](global-flags.md), [`--save-baseline`](global-flags.md), [`--production`](global-flags.md), [`--no-production`](global-flags.md), [`--explain`](global-flags.md).
<!-- generated:flags:health:end -->

With `--workspace`, vital signs, the health score, hotspots, file scores, findings, and `summary.files_analyzed` are all recomputed against the scoped subset.

With `--group-by`, JSON adds `grouped_by` plus a `groups` array. Each group has its own `vital_signs`, `health_score`, `findings`, `file_scores`, `hotspots`, `large_functions`, and `targets`, recomputed against the files of the group. The top-level metrics stay project-wide, so a consumer that ignores grouping still sees the project headline. Human output adds a per-group score / files / hot / p90 summary block (worst first when `--score` is set). Markdown adds a grouped health table. SARIF results carry `properties.group`, and CodeClimate findings carry a top-level `group` field. Compact and badge output fall back to ungrouped output with a stderr note.

## Exit Codes

Section flags (`--score`, `--trend`, `--file-scores`, `--hotspots`, `--ownership`, `--targets`, `--coverage-gaps`, `--shallow-directories`, `--type-coupling`), `--top`, and `--format` (including `--format badge`) select output only; they never scope the gate. The default `health-findings` gate judges every blocking finding after the baseline in every run, and `gate_outcomes` reports the same verdict and `observed` count regardless of displayed sections or format.

| Invocation | Exit 0 when | Exit 1 when |
|------------|-------------|-------------|
| `fallow health` (any section or format) | no blocking finding after baseline | any blocking finding after baseline |
| `--min-score N` | score >= N AND no blocking finding after baseline | score < N OR any blocking finding after baseline |
| `--min-severity LEVEL` | no blocking finding at or above LEVEL | any blocking finding at or above LEVEL |
| `--min-score N --min-severity LEVEL` | score >= N AND no blocking finding >= LEVEL | score < N OR a blocking finding >= LEVEL |
| `--min-score N --no-findings-gate` | score >= N (default findings gate unenforced) | score < N |
| `--report-only` | analysis completed | never |

`--no-findings-gate` (`findings-gate: false` in the GitHub Action, `FALLOW_FINDINGS_GATE: "false"` in GitLab CI) reports `health-findings` with `enforced: false` while leaving explicit gates such as `--min-score` active. `--report-only` keeps every gate verdict with `enforced: false`. Input and comparison errors still exit 2. `--fail-on-findings` and `--ci` promote configured `warn` rules (including `untested-file` and `untested-export`) while rules set to `off` never gate. `--min-score` only adds `health-min-score` and does not disable `health-findings`, `--runtime-coverage`, or coverage-gap gates. When a failing run displays no finding row, stderr names the failed gate, blocking count, and `fallow health --complexity`. For gating only newly-introduced complexity, use `fallow audit --gate new-only`.

`--min-score` with `--hotspots`, `--targets`, `--trend`, or `--save-snapshot` needs full Git history. Without Git history or on a shallow clone, the missing hotspot penalty (up to 10 points) can move the score below the limit. When that missing penalty can change the result, `health-min-score` reports `skipped` and the run exits 2 (also with `--report-only`). Check out full history (`fetch-depth: 0` or `GIT_DEPTH: "0"`), pass `--churn-file`, or remove `--hotspots`, `--targets`, `--trend`, and `--save-snapshot`.

## Examples

```bash
# Full complexity analysis with JSON output
fallow health --format json --quiet

# Project health score with letter grade
fallow health --format json --quiet --score

# CI gate: fail if score below 70
fallow health --format json --quiet --min-score 70

# Top 10 most complex functions
fallow health --format json --quiet --top 10

# Sort by cognitive complexity
fallow health --format json --quiet --sort cognitive

# Custom thresholds
fallow health --format json --quiet --max-cyclomatic 15 --max-cognitive 10

# Per-file health scores
fallow health --format json --quiet --file-scores

# Top 20 files by triage concern
fallow health --format json --quiet --file-scores --top 20

# Only analyze files changed since main
fallow health --format json --quiet --changed-since main

# Single workspace package
fallow health --format json --quiet --workspace my-package

# Health compares the file, function name and finding category. A replacement hotspot is new.
fallow health --format json --quiet --save-baseline fallow-baselines/health.json
fallow health --format json --quiet --baseline fallow-baselines/health.json

# CI: fail if any function is too complex
fallow health --max-cyclomatic 25 --max-cognitive 20 --fail-on-findings --quiet

# Hotspot analysis (complex + frequently changing files)
fallow health --format json --quiet --hotspots

# Hotspots from the last year
fallow health --format json --quiet --hotspots --since 1y

# Hotspots with at least 5 commits
fallow health --format json --quiet --hotspots --min-commits 5

# Top 10 hotspots from the last 90 days
fallow health --format json --quiet --hotspots --since 90d --top 10

# Ranked refactoring recommendations
fallow health --format json --quiet --targets

# Top 5 refactoring targets
fallow health --format json --quiet --targets --top 5

# Only low-effort refactoring targets (quick wins)
fallow health --format json --quiet --effort low

# Save a vital signs snapshot for trend tracking
fallow health --format json --quiet --save-snapshot

# Save snapshot to a custom path
fallow health --format json --quiet --save-snapshot .fallow/baseline-snapshot.json

# Compare current metrics against the most recent snapshot
fallow health --format json --quiet --trend
```

## JSON Output Structure

One function can exceed several thresholds. This excerpt from
`fallow health --max-cyclomatic 2 --format json --quiet --report-only`
shows two findings for `classify`. Both count toward `summary.total_findings`.
Ranking, `--top` and `functions_above_threshold` count the function once.
The excerpt omits actions and unrelated report fields.

```json
{
  "kind": "health",
  "protocol_version": 1,
  "schema_version": 1,
  "type_aware": {
    "enabled": false,
    "version": null
  },
  "version": "4.0.1",
  "elapsed_ms": 0,
  "summary": {
    "total_findings": 2,
    "by_rule": {
      "high-crap-score": 1,
      "high-cyclomatic-complexity": 1
    },
    "files_analyzed": 3,
    "functions_analyzed": 2,
    "functions_above_threshold": 1
  },
  "findings": [
    {
      "rule": "high-cyclomatic-complexity",
      "finding_id": "f1:high-cyclomatic-complexity:ee069d8729e2adec",
      "severity": "error",
      "location": {
        "path": "src/complex.ts",
        "line": 1,
        "col": 7
      },
      "details": {
        "path": "src/complex.ts",
        "name": "classify",
        "line": 1,
        "col": 7,
        "cyclomatic": 13,
        "cognitive": 13,
        "line_count": 15,
        "param_count": 1,
        "exceeded": "cyclomatic",
        "severity": "critical",
        "effective_severity": "error",
        "crap": 182.0,
        "coverage_tier": "none",
        "coverage_source": "estimated"
      }
    },
    {
      "rule": "high-crap-score",
      "finding_id": "f1:high-crap-score:d677f14993f8f826",
      "severity": "error",
      "location": {
        "path": "src/complex.ts",
        "line": 1,
        "col": 7
      },
      "details": {
        "path": "src/complex.ts",
        "name": "classify",
        "line": 1,
        "col": 7,
        "cyclomatic": 13,
        "cognitive": 13,
        "line_count": 15,
        "param_count": 1,
        "exceeded": "crap",
        "severity": "critical",
        "effective_severity": "error",
        "crap": 182.0,
        "coverage_tier": "none",
        "coverage_source": "estimated"
      }
    }
  ]
}
```

`health.thresholdOverrides[]` config entries can raise local cyclomatic, cognitive, CRAP, or unit-size (large-function line-count) ceilings for matching files and optional exact function names. When an override affects output, health JSON includes top-level `threshold_overrides[]` state entries (`active`, `stale`, `insufficient`, or `no_match`). Each entry names the `dimension` it describes (`complexity` or `crap`): one configured override produces one entry per dimension it participates in, so group on `override_index` to count configured overrides rather than counting entries. `insufficient` means the override raised that dimension's ceiling but the matched code still exceeds the raised value, so the finding survives the override. An entry's `outstanding[]` lists every dimension the matched unit still breaches after the override applied, whether or not the entry configures that ceiling, which is how an `active` override can sit next to a surviving finding. `no_match` entries are emitted on full-repo runs (they are suppressed only when the run is scoped by `--changed-since`, `--diff-file`, `--workspace`, or `--changed-workspaces`), so a glob that matches nothing is reported instead of silently doing nothing. Complexity findings evaluated with local ceilings include `effective_thresholds` and `threshold_source: "override"` so agents can see which thresholds drove the finding and avoid treating configured exceptions as hidden suppressions.

When the unit size very-high-risk percentage is >= 3%, the JSON output includes a `large_functions` array listing functions exceeding 60 lines of code:

```json
{
  "large_functions": [
    {
      "path": "src/parser.ts",
      "name": "parseExpression",
      "line": 42,
      "line_count": 95
    }
  ]
}
```

This drill-down shows which specific functions are driving the unit size penalty in the health score, making it actionable without a separate analysis pass.

With `--file-scores`, the JSON output also includes `file_scores` array and `summary.files_scored` / `summary.average_maintainability`:

```json
{
  "summary": {
    "files_scored": 482,
    "average_maintainability": 88.5,
    "coverage_model": "static_estimated",
    "coverage_source_consistency": "uniform"
  },
  "file_scores": [
    {
      "path": "src/parser.ts",
      "fan_in": 8,
      "fan_out": 4,
      "dead_code_ratio": 0.25,
      "complexity_density": 0.22,
      "maintainability_index": 75.1,
      "total_cyclomatic": 42,
      "total_cognitive": 35,
      "function_count": 12,
      "lines": 190,
      "crap_max": 42.0,
      "crap_above_threshold": 2
    }
  ]
}
```

The `file_scores` array is sorted by risk-aware triage concern: the larger of low-MI concern and CRAP risk. This keeps files with very high untested complexity near the top even when their Maintainability Index is not the lowest.

The `crap_max` field is the highest CRAP (Change Risk Anti-Patterns) score among functions in the file, using the canonical formula `CC^2 * (1 - cov/100)^3 + CC`. It is always the raw measured value. The default model (`static_estimated`) estimates per-function coverage from export references: directly test-referenced = 85%, indirectly test-reachable = 40%, untested = 0%. Provide `--coverage <path>` with an Istanbul `coverage-final.json` or raw V8 coverage for measured scores (`istanbul` model; `summary.coverage_input_format` is `istanbul` or `v8`). When CRAP findings use the static estimate, the human output prints one note above the findings that says no coverage file was found; `--explain` adds the estimate tiers to that note. Each CRAP row from the estimate ends with `(estimated coverage)`, the SARIF and CodeClimate messages end with `estimated coverage`, and the note of the `add-tests` or `increase-coverage` action says that the score is an estimate. In JSON, filter on `coverage_source` (`estimated` or `estimated_component_inherited`). An estimated score keeps the severity of the finding. The `crap_above_threshold` field counts functions whose rounded CRAP meets or exceeds their effective ceiling, resolved from `health.thresholdOverrides` over the global `maxCrap` / `--max-crap` value (default 30); it is 0 when CRAP enforcement is disabled (`maxCrap: 0`). Rows whose breaches were let through by configuration carry two additional fields: `crap_exempted` (functions at or above the canonical 30 baseline but below their effective ceiling; omitted when 0) and `crap_effective_threshold` (the lowest effective ceiling among the file's functions, present only when it differs from `summary.max_crap_threshold`). When `--file-scores` is active, `summary.coverage_model` indicates the model used (`"static_estimated"` or `"istanbul"`). When CRAP findings carry `coverage_source`, `summary.coverage_source_consistency` is `uniform` or `mixed`; grouped health JSON mirrors this as `groups[].coverage_source_consistency`.

Maintainability index formula: `100 - (complexity_density × 30) - (dead_code_ratio × 20) - min(ln(fan_out+1) × 4, 15)`, clamped to 0–100. Higher is better. Type-only exports are excluded from dead_code_ratio. Zero-function files (barrels) are excluded by default.

With `--hotspots`, the JSON output includes a `hotspots` array and `hotspot_summary`:

```json
{
  "hotspot_summary": {
    "since": "6 months",
    "min_commits": 3,
    "files_analyzed": 482,
    "files_excluded": 312,
    "shallow_clone": false,
    "clock": {
      "source": "head_commit",
      "epoch_secs": 1788782400,
      "reproducible": true
    }
  },
  "hotspots": [
    {
      "path": "src/parser.ts",
      "score": 92,
      "commits": 28,
      "weighted_commits": 34.5,
      "lines_added": 410,
      "lines_deleted": 180,
      "complexity_density": 0.22,
      "fan_in": 8,
      "trend": "accelerating",
      "median_files_per_commit": 3,
      "median_lines_per_commit": 42
    }
  ]
}
```

`median_files_per_commit` and `median_lines_per_commit` measure change dispersion. They are the medians over the commits that changed the file, and they count analyzed files only. A commit with more analyzed files than `health.changeCoupling.maxFilesPerCommit` (default 30) is not counted. Both fields are absent when the history has no commit ids, for example imported churn without the `commit` field. By default, change dispersion and hotspots use the same 12 months of history.

When the hotspots section runs on git history, the JSON output also includes a `change_coupling` object. It lists hidden pairs: two files that change together while no import or re-export chain connects them. An agent that follows imports does not find the second file of such a pair.

```json
{
  "change_coupling": {
    "since": "12 months",
    "commits_analyzed": 640,
    "commits_skipped": 12,
    "total_pairs": 4,
    "thresholds": {
      "max_files_per_commit": 30,
      "min_revisions": 5,
      "min_shared_revisions": 5,
      "min_degree": 0.3,
      "strong_degree": 0.5
    },
    "pairs": [
      {
        "path_a": "src/api/orders.ts",
        "path_b": "src/ui/order-form.ts",
        "revisions_a": 12,
        "revisions_b": 10,
        "shared_revisions": 9,
        "degree": 0.82,
        "strong": true
      }
    ]
  }
}
```

`degree` is `shared_revisions` divided by the mean of `revisions_a` and `revisions_b`, rounded to two decimals. A pair is `strong` when the rounded `degree` reaches `strong_degree` (0.5). `pairs` is cut to `--top`, and `total_pairs` keeps the full count. The `health.changeCoupling` config object changes the thresholds: `minRevisions` (default 5), `minSharedRevisions` (default 5), `minDegree` (from 0 to 1, default 0.3) and `maxFilesPerCommit` (default 30). Without `--since`, the section reads 12 months of history. The section is advisory: it has no weight in the health score and never gates. A shallow clone, or a window with fewer analyzed commits than `minRevisions`, gives an empty `pairs` list and a `workspace_diagnostics[]` entry with kind `change-coupling-skipped` and `cause` `shallow-clone` or `too-few-commits`.

Hotspot score formula: `normalized_churn × normalized_complexity × 100`, scaled 0–100. Higher means more urgent to refactor. The `trend` field indicates recent change velocity: `accelerating` (increasing churn), `stable` (constant), or `cooling` (decreasing). Files below `--min-commits` are excluded. The `shallow_clone` field warns when git history is truncated (shallow clone), which may undercount commits. The `clock` object reports the single instant `weighted_commits` and ownership `stale_days` were measured against: `source` is `head_commit` (the default, identical for every run over one commit), `environment` (pinned with `FALLOW_CLOCK_EPOCH`), or `wall_clock` (no commit timestamp was readable, so the numbers drift between runs and `reproducible` is false). Pass `epoch_secs` back as `FALLOW_CLOCK_EPOCH` to reproduce a run's churn-derived numbers.

With `--targets`, the JSON output includes a `targets` array with ranked refactoring recommendations:

```json
{
  "targets": [
    {
      "path": "src/parser.ts",
      "priority": 82.5,
      "efficiency": 27.5,
      "recommendation": "Split high-impact file - 25 dependents amplify every change",
      "category": "split_high_impact",
      "effort": "high",
      "confidence": "medium",
      "factors": [
        {
          "metric": "complexity_density",
          "value": 0.75,
          "threshold": 0.3,
          "detail": "density 0.75 exceeds 0.3"
        },
        {
          "metric": "fan_in",
          "value": 25.0,
          "threshold": 10.0,
          "detail": "25 files depend on this"
        }
      ]
    }
  ],
  "target_thresholds": {
    "fan_in_p95": 12.0,
    "fan_in_p75": 5.0,
    "fan_out_p95": 15.0,
    "fan_out_p90": 8
  }
}
```

Targets are sorted by `efficiency` (priority / effort_numeric) descending, surfacing quick wins first. The `target_thresholds` object exposes the adaptive percentile-based thresholds used for scoring. Priority formula: `min(complexity_density, 1) x 30 + hotspot_boost x 25 + dead_code_ratio x 20 + fan_in_norm x 15 + fan_out_norm x 10`, clamped to 0-100. Fan-in and fan-out normalization uses the project's p95 values (with floors). Categories: `urgent_churn_complexity`, `break_circular_dependency`, `split_high_impact`, `remove_dead_code`, `extract_complex_functions`, `extract_dependencies`, `add_test_coverage`, `resolve_hidden_coupling`. Each target includes `efficiency`, `effort` (low/medium/high), `confidence` (high/medium/low, data source reliability), and contributing `factors`.

The `add_test_coverage` category fires when a file has 2+ functions whose rounded CRAP meets or exceeds their effective ceiling (`health.thresholdOverrides` over the global `maxCrap` / `--max-crap`, default 30) and complexity density > 0.3. A file whose breaching functions are all exempted by configuration produces no target. The `crap_max` metric appears in contributing factors for these targets, with `threshold` set to the file's lowest effective ceiling (the run global when no override applies).

The `resolve_hidden_coupling` category fires for a file that has a strong hidden pair (degree at least 0.5) and that no other category claims. The rule runs last, so a file keeps its existing category. The target lists the partner files in `evidence.co_change_partners`, strongest first. Every target of a file with a strong hidden pair also gets the `hidden_coupling` factor.

## Vital Signs

The full `health` JSON output includes a `vital_signs` object with project-wide metrics. A run that selects only `--score` omits it:

```json
{
  "vital_signs": {
    "dead_file_pct": 3.2,
    "dead_export_pct": 8.1,
    "avg_cyclomatic": 4.5,
    "critical_complexity_pct": 1.2,
    "p90_cyclomatic": 12,
    "maintainability_avg": 88.5,
    "maintainability_low_pct": 4.1,
    "hotspot_count": 7,
    "hotspot_top_pct_count": 3,
    "circular_dep_count": 2,
    "circular_deps_per_k_files": 4.1,
    "unused_dep_count": 3,
    "unused_deps_per_k_files": 6.2,
    "unit_size_profile": {
      "low_risk": 82.1,
      "medium_risk": 11.4,
      "high_risk": 4.3,
      "very_high_risk": 2.2
    },
    "functions_over_60_loc_per_k": 22.0,
    "unit_interfacing_profile": {
      "low_risk": 95.6,
      "medium_risk": 3.8,
      "high_risk": 0.5,
      "very_high_risk": 0.1
    },
    "p95_fan_in": 8,
    "coupling_high_pct": 2.3
  }
}
```

Fields are `null` when the corresponding data source is not available (e.g., `hotspot_count` is null without `--hotspots` or when git is not available).

Health score formula v5 retains the v3 scale-invariant density, tail, and thresholded hotspot penalties (`critical_complexity_pct`, `maintainability_low_pct`, `unused_deps_per_k_files`, `circular_deps_per_k_files`, `functions_over_60_loc_per_k`, and `hotspot_count`) and resets score trend comparisons because version 4 corrects the complexity counts (each `?.`, and operator sequences). Formula v4 did the same after it removed React hook-density and prop-count weight from cognitive complexity. The hotspot penalty is `hotspot_count / max(ceil(total_files × 0.01), 1) × 10`, capped at 10. Only files with a hotspot score of at least 50 enter `hotspot_count`; an empty scope has no hotspot penalty. `hotspot_top_pct_count` remains a rank diagnostic and does not determine the penalty.

The `unit_size_profile` and `unit_interfacing_profile` are risk distribution histograms (low risk / medium risk / high risk / very high risk as percentages). `p95_fan_in` is the 95th percentile of incoming dependencies. `coupling_high_pct` is the percentage of files above the effective coupling threshold.

With `--score`, the JSON output includes a `health_score` object:

```json
{
  "health_score": {
    "formula_version": 5,
    "score": 72.9,
    "grade": "B",
    "penalties": {
      "dead_files": 3.1,
      "dead_exports": 6.0,
      "complexity": 0.0,
      "p90_complexity": 0.0,
      "maintainability": 0.0,
      "unused_deps": 10.0,
      "circular_deps": 4.0,
      "unit_size": 0.0,
      "coupling": 0.0,
      "duplication": 4.0
    }
  }
}
```

Score is reproducible: `100 - sum(penalties) == score`. `formula_version` identifies the scoring formula; version 4 retains the v3 penalties and marks the cognitive complexity change for React components so score trends reset across the change. Penalty fields are absent when the pipeline didn't run. `--score` automatically runs duplication analysis; add `--hotspots` (or combine `--score --targets`) when the score should include the churn-backed hotspot penalty. Grades: A (>= 85), B (70-84), C (55-69), D (40-54), F (< 40).

## Health Trend

With `--trend`, the JSON output includes a `health_trend` object comparing current metrics against the most recent saved snapshot:

```json
{
  "health_trend": {
    "compared_to": {
      "timestamp": "2026-03-25T14:30:00Z",
      "git_sha": "a1b2c3d",
      "score": 70.2,
      "grade": "B",
      "score_formula_version": 5
    },
    "metrics": [
      {
        "name": "score",
        "label": "Health Score",
        "previous": 70.2,
        "current": 72.9,
        "delta": 2.7,
        "direction": "improving",
        "unit": ""
      },
      {
        "name": "dead_file_pct",
        "label": "Dead Files",
        "previous": 5.1,
        "current": 4.2,
        "delta": -0.9,
        "direction": "improving",
        "unit": "%",
        "previous_count": { "value": 13, "total": 255 },
        "current_count": { "value": 11, "total": 262 }
      }
    ],
    "snapshots_loaded": 3,
    "overall_direction": "improving"
  }
}
```

Metrics tracked: `score`, `dead_file_pct`, `dead_export_pct`, `avg_cyclomatic`, `maintainability_avg`, `unused_dep_count`, `circular_dep_count`, `hotspot_count`, `unit_size_very_high_pct`, `p95_fan_in`, `duplication_pct`. Each metric includes `direction` (`improving`, `declining`, `stable`). Percentage metrics include `previous_count`/`current_count` with raw numerator and denominator. `--trend` requires at least one saved snapshot in `.fallow/snapshots/`. Current snapshots use schema version 12 and record `score_formula_version`. A score delta is emitted only when both scores exist and their formula versions are known and equal. An older snapshot without this metadata retains its historical score and grade, but has no score delta. Raw metric trends still compare across formula changes. The JSON baseline exposes the stored formula version when known; human, Markdown, GitHub and compact output explain an omitted score comparison.

## Vital Signs Snapshots

`--save-snapshot` persists a `VitalSignsSnapshot` JSON file for trend tracking across runs. Snapshots automatically include the health score and grade. The snapshot contains more detail than the inline `vital_signs` object:

```json
{
  "snapshot_schema_version": 12,
  "timestamp": "2025-12-01T10:30:00Z",
  "score_formula_version": 5,
  "vital_signs": {
    "dead_file_pct": 3.2,
    "dead_export_pct": 8.1,
    "avg_cyclomatic": 4.5,
    "critical_complexity_pct": 1.2,
    "p90_cyclomatic": 12,
    "maintainability_avg": 88.5,
    "maintainability_low_pct": 4.1,
    "hotspot_count": 7,
    "hotspot_top_pct_count": 3,
    "circular_dep_count": 2,
    "circular_deps_per_k_files": 4.1,
    "unused_dep_count": 3,
    "unused_deps_per_k_files": 6.2,
    "functions_over_60_loc_per_k": 22.0
  },
  "counts": {
    "total_files": 482,
    "dead_files": 15,
    "total_exports": 1200,
    "dead_exports": 97,
    "total_dependencies": 42,
    "unused_dependencies": 3
  },
  "git_sha": "abc1234",
  "git_branch": "main",
  "shallow_clone": false
}
```

The snapshot `snapshot_schema_version` is independent of the report `schema_version`. Default path: `.fallow/snapshots/<timestamp>.json`. The `--save-snapshot` flag forces file-scores and hotspot computation to populate all vital signs fields.
