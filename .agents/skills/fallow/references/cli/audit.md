# `audit`: Changed-File Quality Gate

Audits changed files for dead code, complexity, duplication, and styling. Returns a verdict (pass/warn/fail). Purpose-built for PR quality gates and reviewing AI-generated code. When `--base` is not set, the base is the `git merge-base` against the branch's upstream or the remote default (`origin/HEAD`, `origin/main`, `origin/master`); set `FALLOW_AUDIT_BASE` to pin it without a flag. Audit compares with the merge base of a named base and `HEAD`, so later commits of the base branch do not count. Defaults to `--gate new-only`, which fails only on findings introduced by the current changeset and reports inherited findings as context. Under `new-only`, the audit also reports each dead-code finding outside the changed files when the base does not report it. Such a finding is introduced: for example, the change removed the last use of a dependency, a type or a class member, or a config change (for example a removed entry point) made a file unreachable. A finding outside the changed files that the base also reports stays out of the report.

## Flags

<!-- generated:flags:audit:start -->
| Flag | Type | Default | Description |
|---|---|---|---|
| `--production-dead-code` | `bool` | `false` | Run dead-code analysis in production mode for this audit |
| `--production-health` | `bool` | `false` | Run health analysis in production mode for this audit |
| `--production-duplication` | `bool` | `false` | Run duplication analysis in production mode for this audit |
| `--dead-code-baseline` | `string` | - | Compare dead-code findings against a saved baseline (created by `fallow dead-code --save-baseline`). Dead-code findings in the baseline do not count toward the verdict. |
| `--health-baseline` | `string` | - | Compare health findings against a saved baseline (created by `fallow health --save-baseline`). Under `new-only`, use the saved function values and file lengths with `audit.worsenedTolerance` to check growth. Under `all`, exclude findings that the baseline covers. |
| `--duplication-baseline` | `string` | - | Compare clone groups against a saved baseline (created by `fallow duplication --save-baseline`). Clone groups in the baseline do not count toward the verdict. |
| `--max-crap` | `string` | - | Maximum CRAP score threshold (overrides the config file; default: 30.0). Functions at or above this score fail the audit; pair with `--coverage` for measured scores |
| `--coverage` | `string` | - | Path to Istanbul (`coverage-final.json`) or raw V8 coverage (`NODE_V8_COVERAGE` directory or single JSON file) for measured CRAP scores. Also configurable via `FALLOW_COVERAGE` or `health.coverage`. A relative path resolves against `--root`. |
| `--coverage-root` | `string` | - | Absolute path prefix to strip from coverage file paths before matching. Use this if coverage was generated under a different checkout root in CI or Docker; also configurable via `FALLOW_COVERAGE_ROOT` or `health.coverageRoot` |
| `--only-analyses` | `dead-code\|duplication\|health\|architecture` | - | Run only these analyses (comma-separated: `dead-code`, `architecture`, `duplication`, `health`), replacing `audit.deadCode`, `audit.health`, and `audit.duplication`. `dead-code` also selects the architecture report. Review briefs (`--brief`) and walkthroughs always run every analysis, so they reject this option |
| `--skip-analyses` | `dead-code\|duplication\|health\|architecture` | - | Skip these analyses (comma-separated: `dead-code`, `architecture`, `duplication`, `health`) in addition to the `audit.*` config settings. `dead-code` also skips the architecture report. Review briefs (`--brief`) and walkthroughs reject this option |
| `--no-css` | `bool` | `false` | Disable styling analytics in `audit` |
| `--css-deep` | `bool` | `false` | Enable project-wide styling reachability narrowed to changed files (on by default). Overrides `audit.cssDeep = false` in the config file |
| `--no-css-deep` | `bool` | `false` | Disable project-wide CSS reachability while keeping local styling analytics enabled |
| `--gate` | `new-only\|all` | - | Which findings affect the audit verdict: `new-only` (default, fail only on findings introduced by this change) or `all` (fail on every finding in changed files and skip base-snapshot comparison). With `new-only`, fallow also reports each dead-code finding outside the changed files that the base does not report, and such a finding gates. Examples are a dependency, a type, or a class member that lost its last use. |
| `--worsened` | `warn\|error\|off` | - | How a worsened complexity finding affects the audit verdict (`warn`, `error`, or `off`). Overrides `audit.worsened` in the config file and has no effect with `--gate all`. With a saved health anchor, growth must exceed the margin in `audit.worsenedTolerance`. Without one, any increase in complexity or CRAP counts. Line count must increase by at least 5. `warn` (default) raises the verdict to at least `warn` without failure. `error` counts the finding like an introduction. `off` warns only for growth of an exceeded metric. |
| `--no-fail-on-findings` | `bool` | `false` | Keep `warn` findings advisory for this run, also when the config sets `audit.failOnFindings` |
| `--fail-on-weakening` | `all\|test-weakened\|threshold-lowered\|suppression-added\|security-check-removed\|trusted-file-edited\|policy-relaxed\|unique-constraint-removed` | - | Fail the audit with exit code 1 when the change weakens a guardrail. Overrides `audit.failOnWeakening` in the config file. Without a value or with `all`, every kind fails the run. With a list, only the listed kinds fail it, for example `--fail-on-weakening=test-weakened,threshold-lowered`. The `guardrail-weakening` entry of `gate_outcomes` reports the result. The gate is independent of the audit verdict. The review brief and the walkthrough views have no weakening gate and reject this option. |
| `--no-fail-on-weakening` | `bool` | `false` | Turn the guardrail-weakening gate off for this run, also when the config sets `audit.failOnWeakening`. The review brief and the walkthrough views have no weakening gate and reject this option |
| `--no-fail-on-baseline-growth` | `bool` | `false` | Turn the baseline growth gate off for this run, also when the config sets `audit.failOnBaselineGrowth`. The review brief and the walkthrough views have no baseline growth gate and reject this option |
| `--gate-test-files` | `bool` | `false` | Gate complexity findings in test files like findings in other files. Overrides `audit.gateTestFiles` in the config file. A complexity finding in a test file then has no `gate_exemption`, and the gate rules for findings in other files apply to it. |
| `--approve-config-change` | `string` | - | Approve one exact config-locked guardrail weakening with a reason: `<path> <key> <transition> -- <reason>`. Repeatable. Matches one exact config path, rule or key, and transition (for example `.fallowrc.jsonc css-token-drift warn->off -- noisy color tokens`). Matched changes are omitted from blocking findings and recorded in `diff_risk.approved_changes`. Rejected when `--gate-marker agent` is set. |
| `--approve-config-change-file` | `string` | - | Path to a JSON array of structured config approvals resolved by a trusted CI integration (GitHub Action). Hidden. Rejected when `--gate-marker agent` is set |
| `--no-gate-test-files` | `bool` | `false` | Keep complexity findings in test files out of the gate for this run, also when the config sets `audit.gateTestFiles` |
| `--runtime-coverage` | `string` | - | Path to runtime coverage input (a V8 directory, a single V8 JSON file, or an Istanbul `coverage-final.json`). Adds an informational `hot-path-touched` signal alongside audit findings without changing the exit code. A single local capture is free; continuous or multi-capture monitoring requires a license (see `fallow license`) |
| `--min-invocations-hot` | `string` | `100` | Minimum invocation count to classify a function as a hot path when `--runtime-coverage` is set |
| `--mutation-report` | `string` | - | Path to a saved `fallow mutation --format json` report (such as `.fallow/mutation/last-report.json`). The review brief counts surviving mutants on added lines in the `mutation` focus score. Skips files modified since the mutation run and runs no tests. Needs `--brief` or a walkthrough view |
| `--gate-marker` | `string` | - | Internal marker identifying a gate run (such as `pre-commit`), set by the generated Git hook so Fallow Impact can record a containment event when the gate blocks then clears. Hidden. Only `agent` changes the audit: the report has a `guardrails` object, and a new `added-suppression` approval does not count until a commit has it |
| `--staged` | `bool` | `false` | Audit staged changes in the git index instead of the working tree. Compares staged files against `HEAD` (`git diff --cached`) and reads file contents from the index, so unstaged edits and untracked files do not affect the verdict. A file that was staged and then deleted from the working tree is still audited. Because the base is always `HEAD`, `--base` and `--changed-since` are rejected. Used by the generated Git pre-commit hook |
| `--brief` | `bool` | `false` | Render the deterministic review brief instead of the gating audit report. The brief reports the verdict informationally and exits 0, unless a `--type-aware-require complete` gate fails. Compatible with any `--format` |
| `--decisions` | `bool` | `false` | Report only the structural decisions in the change |
| `--max-decisions` | `string` | `4` | Limit the number of decisions to report (3 to 5) |
| `--walkthrough-guide` | `bool` | `false` | Emit a review walkthrough guide for a coding agent: the current digest, review instructions, expected JSON schema, and a graph-snapshot hash. Built strictly from the code graph (never PR text) to resist prompt injection. Implies `--brief` and exits 0, unless a `--type-aware-require complete` gate fails; pass the resulting judgment JSON back via `--walkthrough-file` |
| `--walkthrough-file` | `string` | - | Verify a coding agent's judgment JSON against the current code graph. Rejects unknown `signal_id` values, stale graph-snapshot hashes, and actions outside `block`, `address`, `consider`, or `fyi`. Implies `--brief` and exits 0, unless a `--type-aware-require complete` gate fails; agent text and action labels are advisory and never gate or auto-post |
| `--walkthrough` | `bool` | `false` | Render a staged review walkthrough in the terminal (Stage 1 key changes, Stage 2 mechanical changes), or as Markdown with `--format markdown`. Implies `--brief` and exits 0, unless a `--type-aware-require complete` gate fails. With `--format json`, emits the same guide JSON as `--walkthrough-guide` |
| `--mark-viewed` | `string` | - | Mark one or more changed files as viewed in `.fallow/walkthrough-state.json` before rendering the walkthrough (repeatable). Already-viewed unchanged files collapse into the Cleared panel; stale entries from earlier edits are ignored on render. Applies only with `--walkthrough` |
| `--show-cleared` | `bool` | `false` | Expand the Cleared panel in the walkthrough output to list every deprioritized and already-viewed file. Applies only with `--walkthrough` |
| `--show-deprioritized` | `bool` | `false` | Expand deprioritized files in the human focus map of the review brief (`--brief`). JSON output always includes the `deprioritized` list |
| `--critical-entry` | `string` | - | Compare the eager startup closure of this entry module on base and head (repeatable). The review brief lists the project modules that the change made eager, each with one import chain, and the modules that left the closure. The path is relative to the project root; a path without an extension also matches `main.ts` or `main.js`. Needs `--brief` |

Common global flags for this command: [`--format`](global-flags.md), [`--quiet`](global-flags.md), [`--changed-since`](global-flags.md), [`--diff-file`](global-flags.md), [`--diff-stdin`](global-flags.md), [`--workspace`](global-flags.md), [`--changed-workspaces`](global-flags.md), [`--group-by`](global-flags.md), [`--output-file`](global-flags.md).
<!-- generated:flags:audit:end -->
## Verdicts

| Verdict | Exit code | When |
|---------|-----------|------|
| pass | 0 | No findings in changed files |
| warn | 0 | Findings found, all warn-severity |
| fail | 1 | Error-severity findings found |
| error | 2 | Runtime error (invalid ref, not a git repo) |

With `--gate new-only`, inherited error-severity findings can be present in the JSON output while the verdict remains `pass`; check the `attribution` object and per-finding `introduced` booleans.

A merge of the default branch brings in code that the default branch already has. When the base is auto-detected, audit also compares with the merged default-branch commits: `MERGE_HEAD` of a merge in progress, and the merge-base with the default branch after a merge commit. A finding that one of these commits already has is inherited, so the gate does not block the merge commit or the push after it. Code from a merged branch that the default branch does not contain stays introduced. An explicit `--base` or `FALLOW_AUDIT_BASE` turns this off.

A complexity finding matches its base finding by file path and function name. The line and the exceeded category do not affect the match, and a renamed file keeps its match. A complexity finding is introduced in these cases:

- No base finding matches it.
- The head finding exceeds a metric that the base finding did not exceed, and that metric grew.
- A metric that the head finding exceeds grew, and the finding moved to a higher severity tier (`moderate`, `high`, `critical`).

A change to the threshold alone does not introduce a finding. When one file has more than one finding with the same function name, each base finding matches at most one head finding. Head findings with unchanged metric values and an unchanged line count match first. Head findings with unchanged metric values match next. Then head findings with unchanged cyclomatic and cognitive values match, also when the CRAP score changed, because a change of the coverage input changes the CRAP score. The other findings then match in line order.

Use `fallow health --save-baseline health.json` and set `baselines.health` to `health.json` to limit cumulative growth. The `lines` margin applies to both functions and files with a `long-file` finding. For complexity, line count and CRAP, audit uses the lower saved or base value. The higher measured coverage sets the floor. The defaults for `audit.worsenedTolerance` allow 2 more cyclomatic points, 3 more cognitive points and 5 more lines. A value above this limit makes a matched finding `worsened` unless it is introduced. A CRAP increase counts only if cyclomatic growth exceeds its margin or measured coverage drops below the floor. If the saved anchor has no measurements, use the base measurements. Compare two estimates only when cyclomatic growth exceeds its margin. A CRAP metric that uses the base in place of the saved anchor has its own `anchor_source` of `base`. `fallow config baselines prune` lowers ceilings and raises the coverage floor. Only a new save can loosen these limits or add measurements.

Without an anchor, including after a v3 baseline upgrade, any increase in cyclomatic, cognitive or CRAP counts against the change base. Line count must increase by at least 5. In error mode, `attribution.worsened_diagnostic` explains how to save anchors. Each worsened row includes `anchor`, `tolerance` and `anchor_source` (`baseline` or `base`) in its details. Each complexity finding carries `attribution` (`introduced`, `worsened` or `inherited`). When a value grew, it also carries `worsened_metrics` with the `metric`, the `base` value and the `head` value. An introduced finding that matched a base finding also carries `worsened_metrics`. `attribution.worsened` gives the active mode. `attribution.complexity_worsened` counts the worsened findings, which are also in `complexity_inherited`. `--worsened` (config `audit.worsened`) decides their effect on the verdict:

- `warn` (default): a worsened finding makes the verdict at least `warn`. The exit code stays 0.
- `error`: a worsened finding counts like an introduced finding, so its `complexity` rule decides the verdict.
- `off`: growth only in metrics that the finding does not exceed stays inherited. Growth of an exceeded metric stays `worsened` and makes the verdict at least `warn`.

A complexity finding in a test file does not gate the audit verdict, under either gate. A test file is a spec (`*.test.*`, `*.spec.*`, `*.e2e.*`), a file below a test directory (`__tests__/`, `test/`, `tests/`, `e2e/`), a mock or a fixture. Such a finding has `effective_severity: warn` and `gate_exemption: "test-file"`, and it stays in the report with its attribution. It makes the verdict at least `warn`. `--ci` and `--fail-on-findings` do not count it. `fallow health` still reports it at the severity of its rule. To gate these findings like findings in other files, set `audit.gateTestFiles: true` in the config file, or pass `--gate-test-files` for one run. `--no-gate-test-files` keeps the exemption for one run. A test-file finding then has no `gate_exemption`, and the gate rules for findings in other files apply to it: under `--gate new-only`, an inherited finding still does not gate.

## Guardrail gates

Two config keys make `fallow audit` fail when a change makes a check weaker. The commit gate of `setup agent` and CI read the same keys. `fallow setup agent install` turns both on in a new setup.

- `audit.failOnBaselineGrowth: true`: the audit exits 1 when the change adds a key to a baseline that the config names in `baselines`. The base is the audit base, and HEAD is a valid base for uncommitted work. The first version of a baseline passes. `--no-fail-on-baseline-growth` turns the key off for one run.
- `audit.failOnWeakening`: `true` or a list of kinds. The audit exits 1 when the change gives a signal of an armed kind.

When a gate is on or the run is an agent gate, the JSON has a `guardrails` object:

- `guardrails.weakening.signals[]`: `kind`, `file`, `evidence` and `enforced`. A signal with `enforced: false` does not fail the audit. Tell the user about it.
- `guardrails.baseline_growth.baselines[]`: the `path` of each baseline that the audit loads, with `added_entries` and the new `keys`. `guardrails.baseline_growth.enforced` tells whether the gate is on.

Neither gate changes `verdict`. When a gate fails, fix the finding and remove the suppression or the baseline entry. If the change is necessary, stop and tell the user. Do not turn the gate off: a change that relaxes `audit.failOnBaselineGrowth`, `audit.failOnWeakening` or a `baselines.*` path is a `policy-relaxed` signal.

## Cleared complexity findings

When a change clears a complexity finding, the JSON has a top-level `cleared_complexity` object. Each entry of `functions` names a function (`path`, `name`, `line`) that was over the cyclomatic or the cognitive threshold on the base and is under it on the head. The entry gives facts about how the finding was cleared:

- `cognitive`: the score of the function alone, as `previous` and `current`.
- `expanded_cognitive`: the cognitive total with the single-use helpers and the inline callbacks of the function read inline, as `previous` and `current`. Code in a helper gets the nesting depth of its call site. `inlined_helpers` counts the helpers in the head total.
- `new_helpers`: each new function that the function reaches, with `call_sites`, `parameters`, `read_inline`, `writes_to_argument`, `writes_to_outer_binding` and `status_code_return`.
- `flat_total`: the head total is `flat_total_percent` (90) percent or more of the base total.
- `coupled_helper`: a new helper has `coupled_helper_parameters` (4) or more parameters, or one of the three coupling facts.

These are facts and not findings. Both flags are also true for good refactors: a parser that becomes two passes keeps its total. The object does not change the verdict or the exit code, and it needs no action by itself. It is absent when the audit has no base, or when the change cleared no complexity finding. The comparison reads one file and matches names as text. A function that shares its name with another function of its file is not in `functions`; `not_compared` counts such functions.

## Workspace changes

When a change adds a workspace package or internal workspace dependency, `fallow audit --format json` and the MCP `audit` tool include `workspace_changes`. `workspace_package_added` lists `<manifest>::<name>` keys for workspace packages whose `package.json` did not exist at base, such as `packages/billing/package.json::@acme/billing`. `workspace_dependency_added` lists `<manifest>::<name>` keys for internal workspace dependencies that a changed manifest adds, such as `packages/app/package.json::@acme/shared`. Internal dependencies match the `workspace:` protocol or a discovered workspace package name. The output omits each empty list, and omits `workspace_changes` when both lists are empty.

Human `fallow audit` prints a "Workspace changes" section to stdout, with one line for the added packages and one line for the added dependencies. The runner discovers workspaces from the manifests and `workspaces.patterns`, so the section also appears with `--skip-analyses dead-code`, `--only-analyses duplication`, and `--gate all`. These entries are advisory: they do not change the verdict, the exit code, SARIF, or CodeClimate. With `--workspace` or `--changed-workspaces`, the lists cover only the manifests of the selected workspaces. `fallow audit --brief` reports the same keys in `deltas.workspace_package_added` and `deltas.workspace_dependency_added`, also with `--gate all`.

## JSON contract: which fields are severity-aware

| Field | Severity-aware? | What it counts |
|-------|-----------------|----------------|
| `verdict` | **yes** | Overall outcome honoring per-rule severity (`pass` / `warn` / `fail`) |
| `attribution.*_introduced` | no | Findings introduced by the changeset under `gate: new-only`, ignoring severity |
| `summary.*` | no | All findings in changed files, ignoring severity |
| Per-finding `introduced` | no | Whether each finding was introduced by the changeset |

For CI gating and any "did this PR pass?" question, read `verdict` (or exit code). Counting introduced findings ignores severity and breaks projects with `unused-export: warn`. For agent triage, read `verdict` first, then `attribution` for new-vs-inherited counts, then the per-category finding arrays for actionable details.

The review brief (`fallow audit --brief --format json`) adds `impact_closure.co_change_gap[]` when a changed file has a hidden change-coupling partner that the diff does not touch. Each entry has `changed_file`, `partner_file`, `shared_revisions`, `degree` and a scope `note`. The pairs use the `health.changeCoupling` thresholds over 12 months of history. The fact is advisory: it is history evidence, not proof that the partner must change, and it never gates. The array is absent when it is empty.

The review brief also adds a top-level `test_reach` object: how tests reach each value export whose declaring statement overlaps an added line. `status` is `measured`, or `no-tests` when the project has no test files. `masking` is `active`, `no-mocks` or `capped` (too many distinct mock sets, so mock detection is off). `counts` has one key per `reach` class: `direct` (a test file references the export), `transitive` (tests reach it only through other modules), `mocked-only` (only tests that mock a module on the import path reference it), `none` (tests load the file but do not reference the export), `none-file` (no test loads the file) and `framework` (a literal framework configuration export, such as the Next.js `dynamic` option). `exports[]` lists at most 25 rows that need attention (`mocked-only`, `none`, `none-file`, `transitive`), with `file`, `export_name`, `line`, `reach` and `change`. `change` is `new` when the file did not export the name at the base of the diff (a new export, a renamed export or an export of a new file), else `modified`. A `mocked-only` row adds `tests`, `tests_total`, `test_changed` and `mocked_targets`. `exports_omitted` counts the rows past the cap. `e2e_runner: true` states that the project uses Playwright or Cypress: those tests drive the running app and do not import files, so the reach classes do not count them. The field is absent when no such runner is present. Treat `reach` as an open set and read an unknown value as "needs attention". The section is advisory and never gates. It is absent when the diff changes no value export.

The review brief also adds `deltas.public_api_removed` when a change removes a public export, and omits the array when empty. Each entry holds `export` (the `<rel_path>::<name>` key form of `public_api_added`) and `consumers`. The scope matches `public_api_added`: the non-private root `package.json` and each non-private workspace package that `publicPackages` selects, with no delta for other packages. `consumers` lists sorted root-relative files of other workspace packages that import the export name from the entry module at the base. Same-package files, namespace imports (`import * as ns`), and re-exports (`export * from`) do not count; consumers outside the repository are not visible. The removal delta, `graph_facts.exports_removed`, `graph_facts.api_width_delta`, and the `public-api-contract` decision are advisory and never change the audit verdict or exit code.

The review brief also adds `deltas.public_api_changed` and `deltas.public_api_signature_coverage` when type-aware analysis runs (`--type-aware` or `typeAware` in the config). Fallow compares signatures for each published entry point in the `public_api_added` scope that exists on both sides. `deltas.public_api_changed` lists the changed exports of all compared entry points as sorted `<declaration path>::<exported name>` keys. The key of an export in the type namespace ends in `:type`, for example `src/a.ts::Handler:type`. The brief omits `public_api_changed` when it is empty. `deltas.public_api_signature_coverage` is present when at least one published entry point exists on both sides. It reports `entry_points_compared` (always present), `entry_points_skipped` (with `entry_point`, `base` and `head` reasons, and optional `project`), and `entry_points_out_of_scope` (JS-only `bin` scripts outside every tsconfig). Treat skip reasons as an open set of strings: protocol gap codes plus `declaration-file`, `wildcard-subpath`, `evidence-limit`, and `signatures-unavailable`. With `public_api_signature_coverage` present and no skipped entry point, an absent `public_api_changed` means that Fallow compared every entry point and found no change. Added and removed exports stay in their own arrays. An edit of a comment, of whitespace, or of a function body does not count as a signature change. Fallow does not classify a signature change as additive or breaking: a wider union can break a consumer that checks every case. Review each entry. Both fields are advisory and never change the audit verdict or exit code.

The review brief also adds `deltas.contract_deltas` for syntactic export contract changes across changed TypeScript, JavaScript, Vue, Svelte, and Astro files (including under `--gate all`). It holds four arrays: `changed`, `added`, `removed`, and `incomplete`. Each `changed` item names `file`, `export_name`, `line`, `old_signature`, `new_signature`, `consumer_count`, uncapped `consumers` (sorted non-diff consumer paths resolved through barrel re-exports), and optional `consumers_in_diff` (sorted in-diff consumer paths, omitted when empty). Body-only, comment-only, and formatting-only edits produce zero changed contracts. Incomplete is the default when syntactic analysis cannot prove whether a shape changed (for example `inferred_return_type`, `inferred_type`, `referenced_type_changed`, `unsupported_syntax`, or `parse_error`), reported in `incomplete` with `reason` and optional `detail`. With `--diff-stdin` or `--diff-file`, `deltas.contract_deltas` compares only files in the supplied diff and treats only those files as in-diff when partitioning consumers. The section is advisory and never changes the audit verdict or exit code.

## Examples

```bash
# Auto-detect base branch
fallow audit --format json --quiet

# Explicit base ref
fallow audit --format json --quiet --base main

# Audit last 3 commits
fallow audit --format json --quiet --base HEAD~3

# Strict mode: fail on inherited findings too
fallow audit --format json --quiet --gate all

# Production code only in a monorepo workspace
fallow audit --format json --quiet --production --workspace @app/api

# Production-only health, full-tree dead-code and duplication
fallow audit --format json --quiet --production-health --workspace @app/api

# CI mode (SARIF + fail on findings + quiet)
fallow audit --ci

# Per-analysis baselines: only fail on genuinely new findings
fallow audit \
  --dead-code-baseline fallow-baselines/dead-code.json \
  --health-baseline    fallow-baselines/health.json \
  --duplication-baseline     fallow-baselines/duplication.json
# Set baselines.deadCode, baselines.health and baselines.duplication in the config to use these paths for each audit.
# Use the analysis flags above. The global --baseline and --save-baseline flags exit with code 2 on audit.
```

## JSON Output Structure

```json
{
  "kind": "audit",
  "protocol_version": 1,
  "schema_version": 1,
  "type_aware": { "enabled": false, "version": null },
  "version": "4.3.0",
  "command": "audit",
  "verdict": "fail",
  "changed_files_count": 12,
  "base_ref": "611d151e8250146426ff3178e94207f8a8d3cc7b",
  "base_description": "merge-base with origin/main",
  "head_sha": "d4a2f91",
  "elapsed_ms": 2140,
  "summary": {
    "by_rule": { "unused-export": 2, "high-cyclomatic-complexity": 1 },
    "dead_code_findings": 2,
    "dead_code_has_errors": true,
    "complexity_findings": 1,
    "max_cyclomatic": 28,
    "duplication_clone_groups": 0
  },
  "attribution": {
    "gate": "new-only",
    "dead_code_introduced": 2,
    "dead_code_inherited": 0,
    "complexity_introduced": 1,
    "complexity_inherited": 0,
    "duplication_introduced": 0,
    "duplication_inherited": 0,
    "styling_introduced": 0,
    "styling_inherited": 0
  },
  "dead_code": {
    "schema_version": 1,
    "summary": { "by_rule": { "unused-export": 2 } },
    "findings": [...]
  },
  "architecture": { "schema_version": 1, "summary": { "by_rule": {} }, "findings": [] },
  "health": {
    "schema_version": 1,
    "summary": { "by_rule": { "high-cyclomatic-complexity": 1 } },
    "findings": [...]
  },
  "duplication": { "schema_version": 1, "summary": { "by_rule": {} }, "findings": [] }
}
```

Check the exit code before you use `verdict`. A shallow clone can leave only HEAD as the automatic base. The audit then returns 2 and marks `gate_outcomes["audit-verdict"]` as `skipped`. Fetch the base history and run the audit again. A valid empty diff returns 0.

The `verdict` field is always present. With the default `new-only` gate, the `attribution` object counts introduced vs inherited findings across dead code, complexity, duplication, and styling, and audit sub-results annotate individual findings with `details.introduced`. With `gate=all`, audit skips that extra base-snapshot attribution pass, so introduced/inherited counts stay `0` and per-finding `introduced` fields are omitted. A clone group where each instance lies inside a different instance of one base clone group is inherited: an edit inside one copy of a base clone (a changed line, a renamed parameter) splits the base group into smaller groups, and the change did not write that duplication. A pasted copy in a new file has no base lines, so its clone group stays introduced. A group stays introduced also when every copy holds an added line, because the change then wrote the same text into each copy. Dead code, complexity, and duplication sections follow their respective schemas from the individual commands. Each section carries its own `schema_version`, equal to the version of the `dead-code`, `health` or `duplication` envelope. The root `schema_version` changes only when a root field changes (`verdict`, `summary`, `attribution` and the other root fields). Pin the root version when you read only root fields. Pin the section version when you read a section. When `changed_files_count` is `0`, the audit runs no analysis: the verdict is `pass`, and the output omits `dead_code`, `architecture`, `health` and `duplication`. When the count is above `0`, an absent section means that `skipped` names its analysis: `dead-code`, `architecture`, `duplication` or `health`. A section with zero counts ran and found nothing. In an audit without the dead-code report, `architecture` also holds the data of the shared analysis, for example `production`. The stale baseline data is in `baseline_staleness.architecture`. Read `changed_files_count` before you compare a section with the summary. Thresholds for complexity are inherited from `fallow health` config (defaults: cyclomatic 20, cognitive 15).

Audit materializes a snapshot of the base ref to compare against. The snapshot is not a registered git worktree, so `git worktree list` does not show it and `git worktree prune` has nothing to clean up. When the current checkout has `node_modules`, audit links it into the snapshot so tsconfig `extends` chains into installed packages and path aliases resolve like the working tree. Audit keeps the snapshot in a per-user temp directory and reuses it on the next run against the same base commit. All linked worktrees of one repository share the snapshot. Each changed-code audit reclaims cached snapshots that are older than `audit.cacheMaxAgeDays` (default `30`). It then removes the least recently used snapshots of the repository until the rest fit `audit.cacheMaxSizeMb` (default `10240` MiB per repository). The snapshot of the current run always stays. `fallow config cache status` counts the snapshots. `fallow config cache prune --dry-run` shows each decision, `--max-age-days` and `--max-size-mb` override the limits for one run, and `fallow config cache clear --root <path> --yes` deletes the snapshots of one project.
