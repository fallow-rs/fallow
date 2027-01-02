# Backwards Compatibility Policy

Starting with v1.0, fallow follows [semantic versioning](https://semver.org/).

## Weakening-gate hardening (2027-01-02)

`fallow audit` now detects more config and comment weakenings in the guardrail-weakening gate. No `schema_version` or cache version changes.

- **Blanket suppressions do not hide `weakened-test`.** A blanket `// fallow-ignore-file` comment no longer suppresses `weakened-test` findings. Name the rule (`// fallow-ignore-file weakened-test`) to suppress it.
- **Agent self-approval covers `weakened-test`.** With `--gate-marker agent`, an uncommitted comment that names `weakened-test` emits `threshold-lowered` on a coverage or config file and `test-weakened` on other files. Once committed at `HEAD`, the comment is accepted.
- **Deleting, editing, or shadowing an untrusted base code config fails closed.** When a change deletes, edits, or shadows a winning base `fallow.config.{ts,mts,js,mjs}` without code-config opt-in, Fallow emits `unknown` policy records with `base_path` set and fails the weakening gate with exit 2 without executing base code. An unchanged code config does not trigger this check.
- **All base `audit.failOnWeakening` kinds stay armed.** A config edit in a branch cannot disarm any kind that the base config armed, unless that config edit arrived from the default branch or the caller passes `--no-fail-on-weakening`.
- **Additional monitored config keys.**
  - `policy_changes[]` now compares `audit.deadCode`, `audit.health`, `audit.duplication`, `duplication.enabled`, `audit.worsened`, `audit.gateTestFiles`, `audit.typeAware`, and `typeAware.enabled`.
  - `weakened-test` now compares `overrides` in both directions (including deleted or narrowed stricter entries), `ignoreExportsUsedInFile`, `audit.approvedDependencies` (ignoring `reason`-only edits), `health.maxFileLines`, `health.thresholdOverrides[].maxFileLines`, `duplication.threshold`, `duplication.minTokens`, `duplication.minLines`, and `duplication.minOccurrences`.
  - Adding an `audit.approvedDependencies` entry in the same change as a new dependency still waives `added-dependency`, and now emits a `weakened-test` (`ignore-pattern`) finding that maps to `suppression-added`.
- **CI security scan hardening.** Subdirectory `--root` runs check inherited CI workflow files against the git root, unreadable head files mark the scan incomplete, and CI step detection strips YAML comments outside quotes case-insensitively.

## Unused frozen object members (2026-12-31)

The `unused-frozen-object-member` rule defaults to `off`. Set it in `rules`, in a file override, or with `--only-rules`.

- Each finding has the rule ID `fallow/unused-frozen-object-member` and `kind: "frozen_object_member"`.
- The optional count `summary.unused_frozen_object_members` contributes to `total_findings`. Fallow omits the count when it is zero.
- This rule offers the manual action `review-unused-frozen-object-member` and a line suppression action. No automatic fix is available because initializer expressions can have side effects.
- The parse cache stores the extracted keys and opaque-use markers (`CACHE_VERSION` bump). The duplication cache rebuilds because the new rule shifts cached rule indexes (`DUPLICATION_CACHE_VERSION` bump).
- The dead-code report keeps its current `schema_version`. The SARIF catalog includes the rule even when the project disables it.

## Guardrail gates of an agent setup (2026-12-31)

A new `fallow setup agent install` turns on two audit gates in the project config ([#8051](https://github.com/fallow-rs/fallow/issues/8051)).

- **A new setup changes the config.** It sets `audit.failOnBaselineGrowth: true`, `audit.failOnWeakening` with five kinds, and `minimumVersion`. It creates `.fallowrc.json` when the project has no config. `fallow audit` in CI reads the same keys, so it can fail too. `--no-guardrails` skips the step. An existing setup keeps its config until a run with `--guardrails`. When the config extends an `npm:` package or a URL, the weakening gate fails the change that adds the keys, because it cannot compare the earlier value. The setup output names this case.
- **`audit.failOnBaselineGrowth`** is a new optional key with the default `false`. An older Fallow version rejects it with exit 2. The key covers only the baselines that the config or an audit flag names. It uses the audit base and accepts HEAD as the base. `--fail-on-baseline-growth` and `--baseline-base` keep their behavior. The new flag `--no-fail-on-baseline-growth` turns the key off for one run.
- **`fallow-gate.sh` blocks on every enforced gate.** Before, the script read only `verdict`. An audit that exited 1 with `verdict: "pass"` or `"warn"` did not block the command. Now the script exits 2 and prints the gate lines of the audit. It also blocks when a gate failed and the audit exits 2 because Fallow cannot compare a gate setting. Run `fallow setup agent install` again to update an installed script.
- **The audit JSON has the optional object `guardrails`.** It is present when one of the two gates is on, or with `--gate-marker agent`. With the marker, it also lists signals that no gate enforces (`enforced: false`). Such a signal does not change the exit code.
- **Content of the default branch does not count.** A suppression or a baseline key that arrives in a merge of the default branch gives no signal in the two gates.
- **An agent cannot approve its own suppression.** With `--gate-marker agent`, a new `added-suppression` comment counts only after a commit has it. Other runs accept it as before.
- **`policy_changes[]` has new `key` values**: `audit.failOnBaselineGrowth`, `baselines.deadCode`, `baselines.health` and `baselines.duplication`. To turn the growth key off or to replace a baseline path is a `relaxed` record. If the base config arms `policy-relaxed`, the gate also fails a change that removes the gate from the config.
- **`fallow setup agent`** adds the step `guardrails`, the reasons `existing_setup`, `fallow_too_old` and `config_not_editable`, the status array `gates[]`, and the action `enable-guardrails`. No `schema_version` moves.
## `dynamicallyLoaded` scopes computed imports for caller-closed rules (2026-12-31)

This change applies when `dynamicallyLoaded` matches at least one non-excluded
JS, TS, or component module. `constant-parameter`, `unused-return-key`,
`unused-argument-key`, and the
`constant-parameter` hint in `fallow mutation` then assume that computed
`import()` and `require()` calls load only the matched files. Exports and
re-exports of matched files remain skipped, including ambiguous `export *`
contributors.

- Projects that already set `dynamicallyLoaded` and enable `constant-parameter`
  or `unused-return-key` can receive new findings for exported functions outside
  the matched files. In CI runs where either rule is `error`, or with `--ci` /
  `--fail-on-findings`, those findings can fail the check.
- List every file that a computed `import()` or `require()` can reach in
  `dynamicallyLoaded` (including files loaded by a test harness in default mode,
  or files loaded in another workspace package).
- If `dynamicallyLoaded` is empty, matches zero files, matches only non-code
  files such as JSON or CSS, or has all matched modules excluded by
  `--production`, Fallow keeps the project-wide `opaque-module-load` behavior.

## Omitted security matches (2026-12-29)

`fallow security` adds `matches_without_source_evidence` to the JSON report.
With `--summary`, read `summary.matches_without_source_evidence`.
The count includes only matches that `--candidates` would add.
With `--candidates`, the count is zero.
Older reports lack the field and remain valid.
`fallow report --changed-files` keeps the count from the original scan.
The saved report has no paths for omitted matches.
The count does not affect the findings, gate verdicts or exit codes.

When the scan only omits matches, Fallow now posts a PR comment.
The comment sets `is_clean` to `false` and `check_summary` to `warn`.
The PR decision changes from `success` to `neutral`.

## Symbol traces (2026-12-29)

`fallow trace FILE:SYMBOL` returns the first 50 resolved callee hops by default.
The optional JSON field `callees_omitted` counts the remaining hops.
Use `--limit 0` to restore the complete list.
The limit does not affect callers, unresolved calls or the depth of the trace.
The MCP `trace` tool adds `kind: "symbol-chain"` for this report.
The existing `symbol` kind still returns the type-aware report.

## MCP feedback confirmation, concurrency limits, and remote extends opt-in (2026-12-28)

- **`feedback` submission asks for form confirmation**: on MCP clients that declare form elicitation, `feedback` with `submit: true` displays the repository, issue title, and full body in a confirmation form before running `gh issue create`. On clients without form elicitation, the server no longer starts `gh`; it returns `submitted: false`, `confirmation: "unsupported"`, and the prefilled `new_issue_url` for the user to open manually.
- **`allow_remote_extends` on MCP requires server opt-in**: direct calls that
  pass `allow_remote_extends: true` fail with
  `code: FALLOW_MCP_REMOTE_EXTENDS_DISABLED` and `exit_code: 2` before any
  network request unless the server sets `FALLOW_MCP_ALLOW_REMOTE_EXTENDS=1`
  (or `true`). Code Mode host calls fail with an error carrying
  `FALLOW_MCP_REMOTE_EXTENDS_DISABLED`.
- **Shared concurrency limits on direct tools and `code_execute`**: direct typed calls now check the abandoned-call queue limit (`code: FALLOW_MCP_QUEUE_FULL`, message `The analysis queue is full. Retry this call.`), and direct typed calls and `code_execute` share an active concurrency semaphore of 4 slots.

## Unused argument keys (2026-12-31)

The new rule `unused-argument-key` reports a key that callers set in an object argument and that the function never reads. It defaults to `off`. Set it in `rules`, in a file override, or with `--only-rules`.

- Each finding has the rule ID `fallow/unused-argument-key`. The new array `unused_argument_keys` holds the findings.
- `path`, `line` and `col` name the property in the parameter type. When the parameter has no type, they name the parameter.
- `argument_fields` lists at most 20 properties that pass the key. `argument_field_count` and `call_site_count` count all of them.
- `parameter_name` is absent when the parameter is an object pattern. Use `parameter_index` in that case.
- The optional count `summary.unused_argument_keys` contributes to `total_findings`. Fallow omits the count when it is zero.
- Only this rule offers the manual action `review-unused-argument-key`. The value of a key can have side effects.
- Fallow rebuilds the parse cache and the duplication cache one time.
- The dead-code report keeps its current `schema_version`. The SARIF catalog includes the rule even when the project disables it.

## Unused return keys

The `unused-return-key` rule defaults to `off`. Set it in `rules`, in a file override, or with `--only-rules`.

- Each finding has the rule ID `fallow/unused-return-key`. Its `details` include `function_name`, `key_name`, `path`, `line` and `col`.
- The optional count `summary.unused_return_keys` contributes to `total_findings`. Fallow omits the count when it is zero.
- Only this rule offers the manual action `review-unused-return-key`. A key can have side effects.
- The parse cache stores the keys and their reads. Fallow rebuilds this cache and the duplication cache, which stores suppression indexes.
- The dead-code report keeps its current `schema_version`. The SARIF catalog includes the rule even when the project disables it.

## Absent component slots

The `absent-component-slot` rule defaults to `off`. Set it in `rules`, in a file override, or with `--only-rules`.

- Each finding has the rule ID `fallow/absent-component-slot`. Its `details` include `component_name`, `slot_name`, `path`, `line`, `col`, `outlets`, `inspected_call_sites` and `explanation`.
- `outlets` lists every `<slot>` tag of the name, with `has_fallback`. `line` and `col` give the position of the first tag.
- The optional count `summary.absent_component_slots` contributes to `total_findings`. Fallow omits the count when it is zero.
- Only this rule offers the manual action `review-absent-component-slot`. The suppression comment is an HTML comment.
- The parse cache stores the slots and the callers. Fallow rebuilds this cache and the duplication cache, which stores suppression indexes.
- The dead-code report keeps its current `schema_version`. The SARIF catalog includes the rule even when the project disables it.

## Absent component listeners

The `absent-component-listener` rule defaults to `off`. Set it in `rules`, in a file override, or with `--only-rules`.

- Each finding has the rule ID `fallow/absent-component-listener`. Its `details` include `component_name`, `framework`, `emit_name`, `path`, `line`, `col`, `inspected_call_sites` and `explanation`.
- `line` and `col` give the position of the event in the `defineEmits` type or argument, or in the `emits` option.
- The optional count `summary.absent_component_listeners` contributes to `total_findings`. Fallow omits the count when it is zero.
- Only this rule offers the manual action `review-absent-component-listener`. The suppression comment is a `//` comment in the script block.
- An event that the component declares and never emits stays a finding of `unused-component-emit`. No event gives a finding of both rules.
- The parse cache stores the listeners of each caller. Fallow rebuilds this cache and the duplication cache, which stores suppression indexes.
- The dead-code report keeps its current `schema_version`. The SARIF catalog includes the rule even when the project disables it.

## Missing unique constraints in v4.2 (2026-12-28)

The new rule `missing-unique-constraint` reports a Prisma or Drizzle create that runs only when a read of the same table finds no row, while no unique constraint covers the checked fields.

- The rule defaults to `warn`. It can add findings to a run of `fallow` or `fallow dead-code` in a project that uses Prisma or Drizzle. `--ci` and `--fail-on-findings` fail on a `warn` finding, so such a run can fail after the upgrade. To turn the rule off, set `rules.missing-unique-constraint` to `off`.
- A finding is an entry of `findings[]` with `rule: "missing-unique-constraint"`. Its `details` have `path`, `line`, `col`, `check_line`, `model`, `table`, `fields`, `null_fields`, `schema_path` and `schema_line`. The `summary` object can have the optional count `missing_unique_constraints`, which is absent when the rule finds nothing. The findings count toward `total_findings`.
- `null_fields` lists the fields that the read compares with `null`. A unique constraint does not compare `NULL`, so only a partial unique index covers such a check.
- The shared `actions[].type` enum has the new value `add-unique-constraint`, with `auto_fixable: false`, only for this finding type.
- The `rules` config, `overrides[].rules`, `--only-rules`, `--skip-rules` and the suppression comments accept the new name. The rule ID is `fallow/missing-unique-constraint`, and the `finding_id` prefix is `dc1:missing-unique-constraint:`.
- A saved baseline from an earlier version has no entry for the rule, so its findings are new. No dead-code `schema_version` moves.

`fallow audit` has the new weakening kind `unique-constraint-removed`. A signal names a unique constraint or primary key that a changed Prisma or Drizzle schema file loses, while the model still has all fields of the constraint. It also names a unique index that a new SQL migration drops and that no schema file declares, such as a partial index.

- `audit.failOnWeakening: true`, a bare `--fail-on-weakening` and `--fail-on-weakening=all` now also arm this kind. List the other kinds to leave it out. An older Fallow version rejects `unique-constraint-removed` in `audit.failOnWeakening`.
- A constraint on fewer of the same fields gives no signal. A change from a full to a partial constraint on the same fields gives no signal. A unique index in a new SQL migration of the change also keeps the rule.
- The value is new in the required `kind` enum of `weakening[]`, so the `schema_version` of the `audit-brief`, `review-walkthrough-guide` and `review-walkthrough-validation` reports moves from 1 to 2. `fallow report --from` reads a brief of both versions. An older Fallow version rejects a saved brief of version 2.

## Dropped mapped columns in `fallow audit` in v4.2 (2026-12-27)

`fallow audit` has a new rule, `dropped-mapped-column`. It reports a SQL migration that the change adds when the migration drops or renames a column or a table that the Prisma or Drizzle schema of the merge base still maps.

- The rule defaults to `warn`. A `warn` finding turns a `pass` verdict into `warn`, and the exit code does not change. To turn the rule off, set `rules.dropped-mapped-column` to `off`.
- The finding is in `diff_risk.findings[]` with `rule: "dropped-mapped-column"`. It has no `kind`. `related` lists the later statements of the same migration.
- The `rules` config, `overrides[].rules` and the suppression comments accept the new name. SARIF and CodeClimate use the rule ID `fallow/dropped-mapped-column`.
- Fallow now reads `-- fallow-ignore-next-line <rule>` and `-- fallow-ignore-file <rule>` comments in `.sql` files that `fallow audit` reads.
- With `--diff-file` or `--diff-stdin`, the rule reports only on the migrations of that diff. The other diff-risk rules still read the full change.
- A change without a new migration file starts no extra work. All of this is additive, so no `schema_version` moves.

## Consecutive equal blocks in v4 (2026-12-27)

`fallow duplication` reports two consecutive equal blocks even when the next block starts with the same tokens.
The extra clone group can cause a duplication gate to fail.
For four or more equal blocks in a row, Fallow can report a longer clone with a different `dup:` ID.

## Baseline comparisons and CI arguments (2026-12-26)

A run that reads and saves the same file compares with the previous file.
A missing comparison file gives exit code 2. For the first save, omit the
comparison options. For dead code, architecture and duplication,
`--save-baseline` saves the complete set after the comparison.
This includes new findings that cause exit code 1.

A failed or skipped regression check keeps the saved counts, also with
`--report-only`. To accept the current counts, save them without
`--fail-on-regression`. This rule also applies to `flags --retirement`
and `project info --entry-weight`.

Regression files keep schema version 3. The optional `count_settings` array
records production mode, entry exports, cascade visibility and the use of
a findings baseline. A mismatch gives exit code 2. Older files without this
array still work. Fallow prints a note unless the user sets `--quiet`.

The gate and percentage tolerance use the saved total for the rules that
the run can report. Each counted collection has a field in `dead_code`.
If an older file contains unnamed findings, `--only-rules` or `--skip-rules`
can give exit code 2. A full run keeps the unnamed counts even if the
configuration disables a rule. Save new counts with the same options
and `--save-regression-baseline`.

The GitHub Action and GitLab template split `args` and `FALLOW_ARGS` at
spaces, tabs and line ends. All lines pass through the same checks.
Remove comments from these values. The scripts treat `#` as an argument.

## Optional `creditMergedNamespaces` configuration in v4.1 (2026-12-26)

`FallowConfig` adds an optional `creditMergedNamespaces` boolean (default `false`).

- When `false`, exported type-only namespaces (`export declare namespace X`) keep existing behavior and report as `unused-type` until a consumer references a type member.
- When `true`, using a same-name value export (`X`) in the same file credits the merged namespace. Unused pairs, standalone namespaces, and non-namespace type exports (`export type X`, `export interface X`) keep existing behavior.
- Existing configurations that omit `creditMergedNamespaces` keep identical findings.

## Vitest confirmation runs in `worker_modes` and `duration_ms` in v4.1 (2026-12-26)

When the Vitest companion repeats a mutant run inside one request (for example an isolated confirmation run after a reused-worker kill), the `run_result` adds the optional `worker_runs` array listing each execution's `worker_mode` and `duration_ms`, and `run_result.duration_ms` sums all executions of the request.

- `runner.worker_modes` now tallies each execution under its own worker mode (`isolated`, `shared`, or `reused`) instead of hiding confirmation runs under the deciding run's mode.
- The `worker_mode` field on `run_result` keeps the deciding run's mode, and `worker_runs` is omitted when a request executes once. No `schema_version` moves.

## Drifted-clone ranking and report-only test-harness duplication profile in v4.1 (2026-12-26)

- **Drifted-clone ranking:** In modes that allow token divergence (`structural`, `loose`, `crossLanguage`, `normalization.*` overrides, or `--near`), `CloneGroup` carries optional additive fields `drifted` (omitted when `false`) and `drift_score` (in `(0.0, 1.0]`, omitted when not drifted). Drifted clone groups rank above token-identical copies during report sorting. Default `exact` mode behavior and ordering do not change.
- **Report-only test-harness duplication profile:** `duplication.tests.profile` (or `--test-profile report-only` on `fallow duplication`) accepts `"standard"` (default) or `"report-only"`. When `"report-only"` is active, test-only clone groups (`location: "test"`) move into the additive, non-gating `test_harness_profile` object (`report_only: true`, `clone_groups`, `near_clone_groups`, `stats`). Production `stats.duplication_percentage`, `duplication.threshold`, `code-duplication` error counts, and `--fail-on-findings` gates measure only non-test files and non-test clone groups. Default behavior (`"standard"`) does not change.

## Optional `contractConsumers` configuration in v4.1 (2026-12-26)

`FallowConfig` adds an optional `contractConsumers` array (default `[]`).

- Each entry specifies a project-relative OpenAPI 3.x or Swagger 2.x `spec` path (`.json`, `.yaml`, or `.yml`), `clients` globs for non-JS client files, and optional `handlers` globs scoping which TS/JS files receive credits.
- Existing configurations that omit `contractConsumers` keep identical behavior with no extra file reads.

## Security categories without source evidence in v4.3 (2026-12-31)

The default report of `fallow security` no longer includes `weak-crypto`,
`insecure-randomness` and `postmessage-wildcard-origin` findings that have no
source evidence. The [measured precision](rule-precision.md#default-security-categories)
of these categories is below the 90% floor.

- Findings of these categories with `source_backed: true` stay in the report.
- `matches_without_source_evidence` counts the omitted findings.
- When this filter removes every finding that fails the run, the command exits 2 with a hint. This applies to `--gate`, `--fail-on-findings`, `--ci` and rules set to `error`. A project whose only failing finding is an omitted `weak-crypto` finding now gets exit code 2.
- To keep the previous report, set `"security": { "candidates": ["weak-crypto", "insecure-randomness", "postmessage-wildcard-origin"] }`, or run `fallow security --candidates` for all enabled rules.
- `--only-rules weak-crypto` uses the same filter. Add `--candidates` to see all matches of the rule.
- Rule severities and suppressions do not change.

## Default severity of `low-signal-test` in v4.2 (2026-12-28)

The default severity of `low-signal-test` changes from `off` to `warn` in v4.2.

- A project that does not set the rule gets findings of three categories: `empty-test-body`, `discarded-test-result` and `duplicate-table-case`.
- A project that sets the rule to `warn` or `error` in `rules` or in an override keeps every category that it had. An override changes only the files that it matches.
- An explicit `--only-rules low-signal-test` also keeps every category that it had.
- A project that sets `lowSignalTests.categories` runs the categories in that list. The list has an effect now also when the project does not set the rule.
- With default settings, a new finding is reported, and it does not fail a gate.
- `dead-code --fail-on-findings` and `--ci` promote each `warn` finding to `error`, so a new finding fails these runs. `audit --fail-on-findings` keeps the severity `warn` and fails on a finding that the change introduces.
- `--fail-on-regression` compares counts. A baseline from an older version has no `low-signal-test` count, so the first new finding fails the run. Save the baseline again after the upgrade.
- A `low-signal-test` suppression comment that matches no finding is not stale while the project leaves both the rule and `lowSignalTests.categories` unset. The comment can belong to a category that does not run by default.
- To keep the previous behavior, set `"rules": { "low-signal-test": "off" }` in `.fallowrc.json` (or `low-signal-test = "off"` under `[rules]` in `fallow.toml`).
- `fallow migrate v4` keeps a written `off`. An `off` also disables the rule for `--only-rules low-signal-test`.

## Default severity of `unused-file` in v4.1 (2026-12-25)

The default severity of `unused-file` changes from `error` to `warn` in v4.1.

- With default settings, a new unused file is still reported, and it does not fail a gate.
- Runs with `--fail-on-findings` or `--ci` still promote `warn` findings to `error`.
- To fail gates on unused files with default flags, set `"rules": { "unused-file": "error" }` in `.fallowrc.json` (or `unused-file = "error"` under `[rules]` in `fallow.toml`).

## Analysis selection in v4

| Selection | Version 3 | Version 4 |
| --- | --- | --- |
| Bare `fallow --only dead-code` or `fallow --skip dead-code` | Selects or skips both dead code and architecture. | `dead-code` selects or skips only the dead-code report. Use `--only-analyses dead-code,architecture` or `--skip-analyses dead-code,architecture` to keep both together. The same applies to the GitHub Action and GitLab template with an empty command. |
| Explicit type-aware settings with no selected analysis that uses them | Most options had no effect. | The CLI, MCP and Node reject the input with code 2. A combined run needs dead code, architecture or health. Audit needs its dead-code pass, including architecture. Baseline pruning needs a dead-code or health target. Inherited settings are ignored when no pass uses them. |

### Sections of the combined and audit reports

The JSON of a bare run and of `fallow audit` has a section only for an analysis
that ran. The CLI, MCP and Node omit the sections of the other analyses. The
full report, the `--summary` report and the `--lean` report of a bare run follow
the same rule. Only the CLI has `--lean`.

- `skipped` names each absent analysis: `dead-code`, `architecture`,
  `duplication` or `health`.
- A section with zero counts ran and found nothing.
- Dead code and architecture share one analysis. In a run without the dead-code
  report, the `architecture` section holds the data of that analysis, for
  example `baseline`, `regression` and `production`. An audit report has no
  `baseline` and no `regression` in a section. The stale baseline data is
  in `baseline_staleness.architecture`.
- `summary.total_findings`, `gate_outcomes` and the exit code do not change.
- An audit without changed files runs no analysis. It has no section, and
  `changed_files_count` is `0`. `skipped` names only the analyses that the
  selection or the config leaves out.
- In an audit, the value `dead-code` still selects or skips both reports. The
  value `architecture` selects or skips only the architecture report.
- The review brief runs every analysis, so it has no `skipped` list.

To update a script that reads these reports:

1. Read `skipped` before you read a section. Do not read an absent section as
   zero findings.
2. In a run without the dead-code report, read `baseline`, `regression` and the
   other data of the shared analysis from `architecture`, not from `dead_code`.
3. Read the stale baseline data of that run from
   `baseline_staleness.architecture`.

The prereleases of v4.0.0 wrote an empty `dead_code` or `architecture` section
for a report that the selection left out. `fallow report --from` reads both
forms.

## Audit report options in v4 (2026-12-18)

`fallow audit` exits with code 2 for an option that the selected report does
not read. Version 3 accepted these options and ignored them.

| Report | Rejected options |
| --- | --- |
| `audit --brief`, `--walkthrough`, `--walkthrough-guide` and `--walkthrough-file` | `--only-analyses`, `--skip-analyses`, `--fail-on-weakening`, `--no-fail-on-weakening` |
| `audit` without one of these flags | `--mutation-report` |

The brief and the walkthrough views run every analysis and have no weakening
gate. To limit the analyses or to fail on a weakened guardrail, run
`fallow audit` in a separate command. The config key `audit.failOnWeakening`
stays valid and gates only `fallow audit`. The brief still reads the
type-aware options, and `--type-aware-require complete` still gates it.
`fallow migrate v4` removes the ignored options from scripts and CI files.

## Audit diagnostics in v4 (2026-12-22)

The root `workspace_diagnostics` array of `fallow audit --format json`, the MCP
`audit` tool and the programmatic API is the complete list of the run
([#7028](https://github.com/fallow-rs/fallow/issues/7028)). In version 3, the
root had only the run notices, `dead_code.workspace_diagnostics` had the list
of the dead-code analysis, and the diagnostics of the duplication and health
analyses were not in the report.

- The run notices come first. The other entries follow one time each, sorted
  by path, kind and message.
- An audit without the dead-code analysis has the `health-ignore-unmatched` and
  `duplication-ignore-unmatched` entries of the analyses that it ran. The MCP
  tools and the programmatic API have them too, also in a combined run.
- A consumer that takes each root entry as a run notice must read `kind`.
- `no-source-files-analyzed` is present only when every analysis that ran had
  no source file. The same rule applies to the report of bare `fallow`.
  Version 3 took the kind from any analysis. With `--production-dead-code` on
  a project of test files, the report does not have the kind now, and the
  `empty-analysis` gate of the CI integrations passes.

The `audit-brief` report keeps the diagnostics of the dead-code analysis only.

## Baselines of a bare run in v4 (2026-12-18)

Bare `fallow` reads the health and duplication baselines from the config only.
`--health-baseline`, `--dupes-baseline` and `--duplication-baseline` on a bare
run exit with code 2 and give the replacement.

| v3 option on bare `fallow` | v4 replacement |
| --- | --- |
| `--baseline <PATH>` | No change. The option holds the dead-code baseline. |
| `--health-baseline <PATH>` | `baselines.health` in the config, or `fallow health --baseline <PATH>` |
| `--dupes-baseline <PATH>` | `baselines.duplication` in the config, or `fallow duplication --baseline <PATH>` |

On `fallow audit` and `fallow config baselines prune`, `--health-baseline`
stays and `--dupes-baseline` becomes `--duplication-baseline`. Version 3.59.1
and later accept both duplication names on these two commands.

A config key applies to every command that reads that baseline, so
`fallow migrate v4` does not move a path from a bare command to the config.
It keeps the command unchanged and lists it for a manual edit.

`fallow migrate v4` converts the baseline files that the config names. Version 4
rejects a version 3 file with exit code 2. For a file that only a command option
names, pass its path. Repeat the command for each file:

```sh
fallow migrate v4 --baseline ci/dead-code.json
fallow migrate v4 --baseline ci/dead-code.json --write
```

The migration lists each such file with its command. The load error of
version 4 prints the same command.

A version 3 health baseline without function identities has no conversion. Each
command that reads it exits with code 2. Migrate the config first. Then run
`fallow health --save-baseline <path>` from the project root. The new baseline
accepts all current findings, so review them first.

## Baseline files in v4 (2026-12-23)

A v4 baseline file has `version: 4` and one section for each saved analysis:
`dead_code`, `duplication` and `health`. `fallow architecture` uses the
`dead_code` section. The file has no top-level `kind`.

A command exits 2 when it cannot use the file, also without
`--fail-on-stale-baseline`:

| File | Message |
| --- | --- |
| No section for the command, for example `fallow duplication --baseline` with a file that only `fallow dead-code` saved | The `--save-baseline` command that adds the section |
| A v3 file, or a `dead_code` section with an unknown `identity` | The `fallow migrate v4 --baseline <path>` command |
| A v3 health baseline without function identities | The `fallow health --save-baseline <path>` command |

An audit without changed files also exits 2, but its message is shorter. It
gives no command for a missing section, and it names `fallow migrate v4` for
each v3 file.

`--save-baseline` writes the section of its command and keeps the other
sections. So one file can hold the baselines of all commands. The result is
different when the path already has a file that is not a v4 baseline:

- `fallow duplication` and `fallow health` replace a v3 file of their own
  analysis. The new baseline accepts all current findings.
- For each other v3 file, another JSON document or invalid JSON, the command
  exits 2 and does not change the file. `fallow dead-code` never replaces a v3
  file.

`baseline_staleness` is at the root of each report. A combined run and an audit
key it by section name: `dead_code`, `duplication` and `health`. A run that
reports architecture without dead code uses the key `architecture`.

`gate_trips` is true when an entry of the file is stale, or when a health entry
allows a higher severity than the current finding has. It is false when the run
cannot judge the file. This is the case when `change_scoped` is true, or when a
type-aware run is less complete than the run that saved the file. No v4 run
writes `unrecognised_format`, `saved_by` or `format`. These three fields occur
only in a saved v3 report. `fallow report --from` still reads `unrecognised_format` and
`saved_by`, and shows them in a pull request comment.

## Missing TypeScript projects in v4 (2026-12-17)

| Input with type-aware analysis enabled | Previous result | v4 result |
| --- | --- | --- |
| A missing tsconfig in the selected project list ([#6896](https://github.com/fallow-rs/fallow/issues/6896)) | A single missing project gave exit 0 under `best-effort` or exit 1 under `complete`. A partial list could pass either policy. | Input error 2 under either policy, including with `--report-only`. Correct the path or remove the entry. |

The explicit list wins over `FALLOW_TYPE_AWARE_PROJECTS`, then
`typeAware.projects` in the config. Only the winning list is checked.
Paths are literal and resolve from the project root unless absolute.
The language server shows the message and stays available.

## Invalid comments in v4 audits (2026-12-16)

`fallow audit` now counts `invalid-suppression-marker` in duplication and
`invalid-threshold-override` in health
([#6789](https://github.com/fallow-rs/fallow/issues/6789)).
With `--gate new-only`, each row has `details.introduced`. The audit compares
the rule, relative path, problem, optional token and occurrence with the base.
A line shift preserves attribution. Each extra copy of the same problem in
a file counts as new. The summary gives the total for each rule. The
attribution gives the number of new and inherited findings for each rule.
Only new findings affect the verdict. With `--gate all`, the audit skips the
base comparison and counts all findings in changed files.

The audit uses the severity for each path after it applies `overrides`.
An `off` rule emits no row. An `error` fails the audit. A counted `warn`
gives a warning verdict unless `--fail-on-findings`, `--ci` or
`audit.failOnFindings` makes the verdict fail. The row keeps its severity.

## Audit complexity budgets in v4 (2026-12-16)

`fallow health --save-baseline health.json` saves `health.anchors` by path and
function name. A `long-file` finding uses the file path and `<file>` as its
identity. Its line count has the same margin as a function line count.
Methods with the same name in one file share one anchor. It uses the highest
value for each ceiling and the lowest measured coverage for the floor.
Function anchors follow the same unambiguous file moves as
`identity_finding_counts`. A file length anchor stays at its saved path.
After a move, audit uses the change base for the file length.
Set `baselines.health` to `health.json` or pass
`--health-baseline health.json` to audit. Under `--gate new-only`, audit
compares function and file length findings even when the baseline covers their severity.
A new threshold violation or a higher severity tier still takes precedence.
`--gate all` retains the baseline filter.

For complexity, line count and CRAP, use the lower saved or base value.
The default `audit.worsenedTolerance` is
`{"cyclomatic":2,"cognitive":3,"lines":5}`. A value must exceed the anchor
plus its margin. For example, a cognitive score of 71 allows 74. The fourth
one-point increase reaches 75 and exceeds the budget. A measured CRAP score
must rise above its anchor and either cyclomatic complexity must exceed its
margin or measured coverage must drop below the higher saved or base
percentage. `fallow config baselines prune` lowers ceilings and raises the
coverage floor. Only a new save can loosen these limits or add a measurement.
Prune removes an anchor when the identity has no finding. If a later change
adds the finding again and the base has none, audit reports it as `introduced`.

If the saved function lacks measurements, use the measured base score and
coverage. If both runs use estimates, compare the two estimates only when
cyclomatic complexity exceeds its margin. Never compare a measured score
with an estimate. A CRAP metric that uses the base instead of the function
anchor has its own `anchor_source` of `base` in `worsened_metrics`.

Without an anchor, including after a v3 upgrade, audit compares with the
change base. Any increase in complexity or CRAP counts. Line count must
grow by at least five. In error mode, `attribution.worsened_diagnostic`
explains how to save anchors. Each worsened finding includes `details.anchor`,
`details.tolerance` and `details.anchor_source` (`baseline` or `base`).
`worsened_metrics` keeps the actual base and head values. Cache version 39
includes measured coverage. See [#6657](https://github.com/fallow-rs/fallow/issues/6657).

## Complexity values and function names in v4 (2026-12-23)

Some functions get a higher complexity value, and some get another name
([#7387](https://github.com/fallow-rs/fallow/issues/7387)). A gate or a
baseline can report them after the upgrade.

Each `?.` adds 1 to the cyclomatic complexity of its function. Version 3
counted only the last access or call of a chain.

| Expression | Version 3 adds | Version 4 adds |
| --- | --- | --- |
| `a?.b` | 1 | 1 |
| `a?.b.c` | 0 | 1 |
| `a?.b?.c` | 1 | 2 |
| `a.b?.().c` | 0 | 1 |

Cognitive complexity reads the operators of one logical expression in source
order. The first operator adds 1, and each change of operator adds 1. An
expression in a call argument, a ternary branch, a JSX element or after `!`
is separate. The value can also fall: parentheses on the right side do
not start a sequence.

| Expression | Version 3 adds | Version 4 adds |
| --- | --- | --- |
| `a && !(b && c)` | 1 | 2 |
| `f(a && b) && c` | 1 | 2 |
| `a \|\| b && c \|\| d` | 2 | 3 |
| `a && b && (c && d)` | 2 | 1 |

Component templates counted each `?.` before. Their operator sequences now
follow the same rule: `a && f(x) && b` adds 1 in place of 2.

A method or class field keeps its name below a decorator with a function or
an object, for example `@Query(() => [Recipe]) recipes() {}` or
`@Query({ nullable: true }) recipes() {}`. Version 3 gave the name `recipes`
to a callback without a name of its own. It reported the method as
`<anonymous>`, and an arrow function in a class field as `<arrow>`. The
callback is now `<arrow>` or `<anonymous>`. An `accessor` field also gives its
name to its function. A class expression does not give the name of its
variable to a function in the class.

- CRAP scores rise with the cyclomatic value, and the health score can go
  down. `HEALTH_SCORE_FORMULA_VERSION` moves from 4 to 5, so `--trend` gives
  no score change across the two versions. No `schema_version` moves.
- A saved health baseline holds the old values and names. A function whose
  severity tier rises, or whose name changes, is reported again.
  `fallow migrate v4` prints a note when a baseline has a function name that a
  decorator or an accessor field changed. Review the findings, then run
  `fallow health --save-baseline <path>` with version 4.
- Function anchors (`health.anchors`) hold the old values also. With
  `audit.worsened` on, a function can exceed its anchor and margin without an
  edit. The same command saves new anchors.

## Minimum token count in v4 (2026-12-23)

`duplication.minTokens: 0` and `fallow duplication --min-tokens 0` exit with
code 2. The MCP tools and the Node bindings refuse the value too. In version 3,
Fallow found no clone with this value, so the duplication gate passed on every
project. Use 1 or more. To turn duplication off, set the `code-duplication`
rule to `off`.

## Health exit gates in v4 (2026-12-16)

Section flags (`--score`, `--trend`, `--file-scores`, `--hotspots`,
`--ownership`, `--targets`, `--coverage-gaps`, `--shallow-directories`,
`--type-coupling`), `--top`, and `--format` (including `--format badge`)
select output only. They never scope the gate
([#6730](https://github.com/fallow-rs/fallow/issues/6730)).

- The default `health-findings` gate judges every blocking complexity finding
  after the baseline in every run, regardless of which sections or format the
  run displays. `gate_outcomes` reports the same verdict and `observed` count
  for every section selection and output format.
- `--min-score` adds `health-min-score` alongside `health-findings` (or
  `--min-severity` if also set); it no longer makes findings informational.
  Pass `--no-findings-gate` (`findings-gate: false` in the GitHub Action,
  `FALLOW_FINDINGS_GATE: "false"` in GitLab CI) to keep explicit gates such as
  `--min-score` active without enforcing `health-findings`, or `--report-only`
  to make every gate advisory.
- When a failing run displays no finding row, Fallow names the failed gate and
  blocking count on stderr and tells how to list the findings
  (`fallow health --complexity`).
- `--fail-on-findings` and `--ci` promote configured `warn` rules, including
  `untested-file` and `untested-export`, while rules set to `off` never gate.
- `fallow migrate v4` flags affected view-only, badge, and `--min-score`
  `fallow health` invocations in `package.json`, GitHub workflows,
  `.gitlab-ci.yml`, and scripts. Under `--preserve-v3-defaults`, affected
  invocations add `--no-findings-gate`, `findings-gate: false`, or
  `FALLOW_FINDINGS_GATE: "false"` so explicit and config gates stay active.
  Runs with `--css` without `--complexity`, `--min-score` combined with
  warning promotion (`--fail-on-findings` / `--ci`), explicit
  `findings-gate: true` or `report-only`, or dynamic values emit a manual
  review note instead. Gating GitHub Action (`command: health`) and GitLab CI
  (`FALLOW_COMMAND: health`) steps also receive a note (unless all four
  complexity rules are configured at `error` with no lowering override) that
  v4 fails only on blocking (`error`) findings (or blocking findings at or
  above `min-severity`), whereas v3 counted every function above a complexity
  threshold including `warn`.

## Hotspot window in v4 (2026-12-23)

`fallow health --since` exits with code 2 for a value that is not a duration
(`6m`, `90d`, `1y`, `2w`) and not a calendar date (`2025-06-01`). The MCP tool
and the Node bindings refuse the value too. Version 3 exited 0.
For a value such as `abc`, it printed a warning and left out the hotspots. For a
date that does not exist, such as `2025-13-45`, it printed no warning. A valid
window without commits is a normal run.
`--since` does not accept a Git ref. Use `--changed-since` for a ref.

## Fix previews in v4 (2026-12-16)

`fallow fix` and `fix_preview` keep an export or member when a file outside
the graph imports the export or the owner of the member.
The entry has `skip_reason: "excluded_importer"`. Its `help` names the importer
relative to the project or workspace root. The optional
`skipped_excluded_importers` count includes these entries. The `skipped` total
excludes them. An incomplete scan prevents export and member removals with
`low_confidence_incomplete_analysis`. The scan checks up to 20,000 files
and 256 MiB of source text.

In production mode, `fallow fix --production` keeps an unused enum member that
a test-side file reads, and an unused dependency that a test-side file imports.
The `remove_enum_member` or `remove_dependency` entry has `applied: false`,
`skipped: true`, `skip_reason: "test_importers"` and `help`, and the
`skipped_test_importers` count includes it. In `findings[]`, the rules
`unused-enum-member`, `unused-dependency`, `unused-dev-dependency` and
`unused-optional-dependency` gain the optional field `details.test_importers`,
with the shape that `unused-export` has. The removal action then has
`auto_fixable: false` and the reason in `note`. Before v4.2, an import of the
enum in a test withheld each unused member with
`skip_reason: "excluded_importer"`. That reason now applies in production mode
only when Fallow cannot resolve the path alias of the import. A member that no
reachable test-side file reads is now removed. `schema_version` does not change.

The `root-inside-workspace` diagnostic tells you when the analysis root is
a workspace member. Run Fallow from the workspace root to include sibling
packages in the analysis. This advisory diagnostic does not change the exit code.

A removal that needs a trailing `export {};` carries `adds_module_marker: true`.
The plan includes the insertion. Unused type exports can now have an edit.
Read `skipped` before counting edits in `fixes`. The reasons `no_safe_edit`
and `post_edit_check` count toward the top-level `skipped` total. A config
above the analysis root gets `config_above_root: true` and `config_root` on
the edit. Fallow can apply the edit from the package root. See the
[fix reference](../npm/fallow/skills/fallow/references/cli/fix.md).

## Rule registry in v4 (2026-12-16)

`rules.suppressions` also sets `invalid-suppression-marker`. A job that sets `rules.invalid-suppression-marker: error` or gates on all findings can fail for a range marker that v3 reported as a note.

`fallow health` reports invalid `fallow-override-threshold-next-line` comments in `findings` instead of `inline_threshold_override_problems`. The `invalid-threshold-override` rule belongs to `suppressions` and defaults to `warn`. A job that sets `rules.invalid-threshold-override: error` or gates on all findings can fail where v3 printed a note.

`fallow schema rules` prints the version 2 document packaged as
`fallow/rule-registry.json`. Its top-level fields are `schema_version`,
`source` and `rules`. It lists indexed rules first, then unindexed rules
by ID. The capability manifest, CLI reference and MCP `fallow://rules`
resource list the same IDs in `fallow explain` order.

Each row has a boolean `configurable`. Only set `rules.<id>` when it is
true. For example, `feature-flag` accepts a severity and `mutation-survived`
does not. A diagnostic can have a null `default_severity`. The
`introduced-clone-group` setting controls the audit verdict without
emitting a separate finding. Group keys appear in `rule_groups`.

The catalog adds 15 rows. The CodeClimate `check_name` for flag retirement
changes from `fallow/flag-retirement` to `fallow/flag-retirement-candidate`
to match the SARIF `ruleId`. Update any filters on the old check name.

When `fallow report --from` renders annotations as SARIF or CodeClimate,
the title `High complexity (<band>)` for a finding that exceeds both
thresholds maps to `fallow/high-cyclomatic-complexity` in place of
`fallow/high-complexity--<band>`. Optional component prop findings use
`fallow/absent-component-prop` in place of `fallow/absent-optional-component-prop`.
These IDs match live analysis ([#6736](https://github.com/fallow-rs/fallow/issues/6736)).

## Grok Build (formerly Cursor) in v4

Use `--harness grok` for `fallow setup agent install` and
`fallow setup agent uninstall`. In JSON, `"harness": "grok"` replaces
`"harness": "cursor"`. The values `cursor` and `grok-build` exit with code 2.
For example, the CLI reports `Unknown harness 'cursor'. Cursor is now Grok Build. Use 'grok'.`

For Grok Build, `fallow setup agent install --harness grok` puts each project
skill in `.agents/skills/` for the Agents Window and in `.grok/skills/` for
the terminal. With `--user`, both use `~/.agents/skills/` only. Project
uninstall keeps the shared skills if Codex still uses them.

For each new skill installation, Fallow records a hash of `SKILL.md`.
Status reports a changed file as `edited`. Install and uninstall return
`user_edited` before they replace or remove it unless you use `--force`.
The hash ignores line ending differences and excludes reference files.

Both `fallow migrate v4` and `fallow migrate v4 --preserve-v3-defaults`
rewrite `--harness cursor` to `--harness grok` on install and uninstall.
This includes the equals form and comma-separated lists. If a variable
sets the value, the migration asks you to update it by hand.

## CLI command paths in v4 (2026-12-16)

Use the following paths in scripts and integrations. An old path exits with
code 2 and gives a replacement. A group name alone prints its commands on
stderr and exits with code 2. Use `fallow config show` to print the config.
Use `--help` to print group help on stdout with exit code 0.

| v3 command after `fallow` | v4 command after `fallow` |
| --- | --- |
| `dupes` | `duplication` |
| `check` | `dead-code` |
| `review` | `audit --brief` |
| `setup-hooks` | `setup hooks install --target agent` or `setup agent install` |
| `config-schema` | `schema config` |
| `plugin-schema` | `schema plugin` |
| `rule-pack-schema` | `schema rule-pack` |
| `trace-error` | `trace error` |
| `audit-cache prune` | `config cache prune` |
| `audit-cache remove` | `config cache clear` |
| `hooks` | `setup hooks` |
| `agent` | `setup agent` |
| `ci-template` | `setup ci-template` |
| `recommend` | `setup recommend` |
| `type-aware` | `setup type-aware` |
| `plugin-check` | `config plugins` |
| `rule-pack` | `config rule-pack` |
| `baselines` | `config baselines` |
| `config` | `config show` |
| `list --boundaries` | `project boundaries` |
| `list --workspaces` | `project workspaces` |
| `list` | `project info` |
| `workspaces` | `project workspaces` |
| `suppressions` | `project suppressions` |
| `impact` | `project impact` |
| `decision-surface` | `audit --decisions` |

Run `fallow migrate v4` to preview the changes. The migration lists manual
steps for `setup-hooks`, scripts it cannot edit, and lists that combine
different views. Run a separate command for each view. For example, replace
`fallow list --files --workspaces` with `fallow project info --files` and
`fallow project workspaces`. For hook removal, use
`fallow setup hooks uninstall --target agent`.

Existing gate scripts can still call `fallow hooks gate-runtime` and its
`probe` operation. The protocol is `fallow-gate-json-v1`. The extension
name for the type-aware companion stays `type-aware`.

The CLI reference, capability manifest, report schema titles and suggested
commands use the new paths. Report kinds stay the same. The manifest adds
`subcommand_flags` for the three groups. The doctor report can include a
`command-path` warning for an old command in a managed file. All 15 MCP
tool names stay the same.

## Baseline pruning in v4 (2026-12-15)

When a health or duplication baseline has different settings from the current
run, `fallow config baselines prune` reports `settings-mismatch` in the file's JSON
`reason_code`. Earlier v4 builds reported `parse-error` for this case. The
command leaves that section unchanged and exits with code 2. Restore the
saved settings to prune it, or review the findings and save a new baseline.
A health baseline applies with and without type-aware analysis. `fallow audit`
also accepts each saved `crap_coverage`, because it always uses the estimate.

## GitHub Action and GitLab CI in v4 (2026-12-15)

Both integrations require report protocol 1. They read the analysis result
from `exit_code` at the root of the report. An incomplete required comparison
still fails with exit code 2 in report-only mode. A removed option with a
nonempty value, including `false` or `0`, also stops the job with exit code 2.
Remove each old setting after you set its replacement.

The fingerprint of a finding stays the same. A v4 job matches only
`fallow-fingerprint:v4:` markers. It can post a comment once more for a
finding that has only a v3 thread. Close old threads manually.

An audit on an event without a base commit, such as `push`, `schedule` or
`workflow_dispatch`, compares `HEAD` with itself. The Action and the template
exit with code 0 and warn that the audit checked nothing. In a shallow clone,
`fallow audit` itself exits with code 2, and the saved report keeps
`exit_code: 2`. To check the commits, run the audit on pull or merge requests,
or set `changed-since` (`FALLOW_CHANGED_SINCE`). For a push,
`${{ github.event.before }}` or `$CI_COMMIT_BEFORE_SHA` is the previous commit.
That value is all zeros on the first push of a branch, and the audit then exits
with code 2. In a shallow clone, these also exit with code 2: a pull request,
merge group or merge request without its base, a tag, and a GitLab branch that
is not the default branch. In a full clone, `fallow audit` can detect a base.

Both integrations write their output files after the analysis. The audit no
longer counts `fallow-results.json` and `fallow-stderr.log` as changed files.

### Inputs for one command

In v3, both integrations ignored most inputs that the command did not use, and
the job passed. In v4, the job exits with code 2. The Action checks the inputs
in its first step. The GitLab template checks them before mutation testing and
the analysis. The error names each such input and the commands that use it.

| Action input | GitLab variable | Commands that use it |
|---|---|---|
| `fail-on-regression`, `tolerance`, `regression-baseline`, `save-regression-baseline` | `FALLOW_FAIL_ON_REGRESSION`, `FALLOW_TOLERANCE`, `FALLOW_REGRESSION_BASELINE`, `FALLOW_SAVE_REGRESSION_BASELINE` | combined run, `dead-code`, `architecture` |
| `only-analyses`, `skip-analyses` | `FALLOW_ONLY_ANALYSES`, `FALLOW_SKIP_ANALYSES` | combined run, `audit` |
| `gate`, `worsened` | `FALLOW_AUDIT_GATE`, `FALLOW_AUDIT_WORSENED` | `audit` |
| `security-gate` | `FALLOW_SECURITY_GATE` | `security` |
| `score`, `trend`, `save-snapshot`, `min-score`, `min-severity` | `FALLOW_SCORE`, `FALLOW_TREND`, `FALLOW_SAVE_SNAPSHOT`, `FALLOW_MIN_SCORE`, `FALLOW_MIN_SEVERITY` | `health` |
| `coverage`, `coverage-root` | `FALLOW_COVERAGE`, `FALLOW_COVERAGE_ROOT` | combined run, `health`, `audit` |
| `runtime-coverage` | `FALLOW_PRODUCTION_COVERAGE` | `health`, `audit`, `security` |
| `production` | `FALLOW_PRODUCTION` | combined run and each command except `security` |
| `fail-on-findings` | `FALLOW_FAIL_ON_FINDINGS` | combined run and each command except `fix` |
| `baseline`, `fail-on-stale-baseline` | `FALLOW_BASELINE`, `FALLOW_FAIL_ON_STALE_BASELINE` | combined run and each command except `fix` and `security` |
| `save-baseline` | `FALLOW_SAVE_BASELINE` | combined run, `dead-code`, `architecture`, `duplication`, `health` |

In v3, a run without a command also used `score`, `trend` and `save-snapshot`.
In v4, move them to a separate step or job with the `health` command.

Remove the input, or select a command that uses it. A default value never
causes this error. In GitLab, a variable in the global `variables:` section
applies to every job. Set it to `""` in a job whose command does not use it.
`fallow migrate v4` renames `only` and `skip`. It prints a note for each input
that the command does not use, with the commands that use it. It does not remove
the input.

### GitHub Action

Use `fallow-rs/fallow@v4` with fallow 4. The `version` input defaults to `^4`.
A project dependency does not select the CLI version. To keep fallow 3, use
`fallow-rs/fallow@v3`.

Use `only-analyses` and `skip-analyses` for analyses. Use `only-rules` and
`skip-rules` for rule codes or groups. For example, use `unused-export` for
one rule and `cycles` for the cycle group. The CLI checks each list.
To keep the v3 dependency checks, set `only-rules: unused-deps,misplaced-deps`.

In v3, the GitHub Action and GitLab CI failed on any clone group by default.
In v4, `rules.code-duplication` defaults to `warn` on all surfaces. Set it
to `error` to fail on any clone group. Each group uses the highest severity
of its files after `overrides`. The `duplication-findings` gate counts groups
at `error` after suppressions and the baseline. The percentage threshold
applies separately. Only a configured threshold has a gate. If the rule
is `off` or excluded, Fallow hides its findings. The findings gate and
any configured threshold gate report `skipped`. Audit uses
`introduced-clone-group` for its verdict. The rule does not change audit,
the health score or `--trace`. Use `duplication.ignore` to exclude files
from detection.

Fallow saves and matches a duplication baseline against all detected
groups. The rule severity changes only which groups the run reports.

For a duplication step, `migrate v4 --preserve-v3-defaults` enables
`fail-on-findings` or `FALLOW_FAIL_ON_FINDINGS`. This also promotes
`invalid-suppression-marker` and `stale-suppression` warnings to errors.
For a combined run, the migration gives instructions so you can keep
other warnings advisory.

Replace `command: dupes` with `command: duplication`. Use `duplication`
in analysis lists and in the config.

Replace `command: check` with `command: dead-code`. For `circular-deps`, use
`command: architecture` and `only-rules: cycles`. To run both checks, use
two steps or a combined run. Replace the three baseline inputs with
`baseline` and supply one v4 container. Remove references to the
`baseline-saved-by` and `baseline-unrecognised` outputs. The report no
longer includes these values.

Use `command: fix` only for previews. Keep `dry-run: true`.
A request to apply fixes stops the job with exit code 2.
Remove `--yes`, `--force` and `--plan` from `args`.
Review the JSON preview. Run `fallow fix --plan <FILE>` separately
on the same revision with the same scope and policy options.

Use `--no-findings-gate` in any format to keep the default verdicts with
`enforced: false`. Explicit gates such as `--min-severity`, `--min-score`,
baseline checks and `security --gate` stay active. Combining
`--no-findings-gate` with `--fail-on-findings` or `--ci` exits 2.
You can combine it with `--report-only` to disable all analysis gates.
Replace the CLI flag `--fail-on-issues` with `--fail-on-findings`.

For `audit`, replace `--fail-on-warnings` with `--fail-on-findings` and
`audit.failOnWarnings` with `audit.failOnFindings`. The old names cause
exit 2. Use `--no-fail-on-findings` in place of `--no-fail-on-warnings`
to override the config for one run. Use `failOnFindings` in Node and
`fail_on_findings` in MCP. An explicit `false` overrides the config.
The audit verdict changes from `warn` to `fail` only for warnings that
the active gate counts. Each finding keeps its severity. A finding with a
`gate_exemption` does not count. The JSON
`policy_changes` records use the key `audit.failOnFindings`.
With `--no-findings-gate`, a failed verdict has `enforced: false`.

Run `fallow migrate v4` to update config files and scripts. In v3,
`fallow audit` ignored the warning policy of `--fail-on-issues` and `--ci`.
The migration warns that these commands can now fail on counted warnings.
By default it adds `--fail-on-findings` to `audit --ci` so that 3.59 and v4
use the same verdict. The `--ci` flag keeps its output defaults.
With `--preserve-v3-defaults`, it removes `--fail-on-issues` from audit
and replaces `--ci` with `--format sarif --quiet`.

The Action uses `findings-gate` (default `true`) for default gates. Set
`fail-on-findings: true` to pass `--fail-on-findings` and promote warnings.
The default is `false`. For `command: audit`, this input and the GitLab
variable `FALLOW_FAIL_ON_FINDINGS: "true"` fail the verdict on counted warnings.
Node accepts `findingsGate` and `failOnFindings` with the same defaults.
The MCP tools `analyze`, `audit` and `security` accept `findings_gate` and
`fail_on_findings`. Conflicting settings cause an input error.
MCP and Node reject an option that the selected report does not use, as the
CLI does. An option with its default value passes.

Set `report-only: true` to publish findings without enforcing analysis gates.
Replace `steps.fallow.outputs.issues` with `steps.fallow.outputs.findings`
if the step ID is `fallow`. The output reads `summary.total_findings`,
which replaces `summary.total_issues`. It includes warnings. A fix plan
lists edits in `fixes` and reports zero findings.

| Removed Action input | Replacement |
|---|---|
| `issue-types` | `only-rules`. Use `boundaries` for boundary checks and `policy-violation` for policy. |
| `only` | `only-analyses` |
| `skip` | `skip-analyses` |
| `fail-on-issues` | `findings-gate` |
| `dupes-mode` | `duplication.mode` in `.fallowrc` |
| `min-tokens` | `duplication.minTokens` in `.fallowrc` |
| `min-lines` | `duplication.minLines` in `.fallowrc` |
| `threshold` | `duplication.threshold` in `.fallowrc` |
| `skip-local` | `duplication.skipLocal` in `.fallowrc` |
| `cross-language` | `duplication.crossLanguage` in `.fallowrc` |
| `ignore-imports` | `duplication.ignoreImports` in `.fallowrc` |
| `max-cyclomatic` | `health.maxCyclomatic` in `.fallowrc` |
| `max-cognitive` | `health.maxCognitive` in `.fallowrc` |
| `max-crap` | `health.maxCrap` in `.fallowrc` |
| `max-file-lines` | `health.maxFileLines` in `.fallowrc` |
| `top` | `--top` in `args` |
| `sort` | `--sort` in `args` |
| `file-scores` | `--file-scores` in `args` |
| `hotspots` | `--hotspots` in `args` |
| `targets` | `--targets` in `args` |
| `complexity` | `--complexity` in `args` |
| `since` | `--since` in `args` |
| `min-commits` | `--min-commits` in `args` |
| `min-invocations-hot` | `--min-invocations-hot` in `args` |
| `min-observation-volume` | `--min-observation-volume` in `args` |
| `low-traffic-threshold` | `--low-traffic-threshold` in `args` |
| `production-dead-code` | `production.deadCode` in `.fallowrc` |
| `dead-code-baseline` | `baseline` |
| `production-health` | `production.health` in `.fallowrc` |
| `health-baseline` | `baseline` |
| `production-dupes` | `production.duplication` in `.fallowrc` |
| `dupes-baseline` | `baseline` |
| `include-entry-exports` | `includeEntryExports` in `.fallowrc` |
| `type-aware-projects` | `typeAware.projects` in `.fallowrc` |
| `type-aware-require` | `typeAware.require` in `.fallowrc` |

With `sarif: true`, the v4 Action uploads these code scanning categories:

- Combined run (no `command`): `fallow/dead-code/`, `fallow/duplication/`, and `fallow/health/`.
- `command: audit`: `fallow/audit/dead-code/`, `fallow/audit/duplication/`, `fallow/audit/health/`, and `fallow/audit/diff-risk/`.
- Single-command run (`dead-code`, `duplication`, `health`, `architecture`, `security`): `fallow`.

Older v3 runs uploaded `fallow` (for a combined run with the default `format: sarif`), `fallow/dupes/` (for a combined run with `sarif: true` and another `format`), and `fallow/audit/dupes/` (for `audit`). Because v4 no longer uploads to those old categories, their existing alerts stay open next to the new ones until you remove the old configuration. After the first v4 upload on the default branch, open **Security > Code scanning > Tool status** (or open a stale alert and click the default branch under **Affected branches**), select the stale configuration, and click **Delete configuration**. Keep the `fallow` configuration if another job still runs a single command, because that job still uploads to `fallow`.

### GitLab CI

Use the v4 template with fallow 4. `FALLOW_VERSION` defaults to `^4`.
With `FALLOW_SKIP_INSTALL=true`, the template checks the version on `PATH`.
To keep fallow 3, use the v3 template.

Use `FALLOW_ONLY_ANALYSES` and `FALLOW_SKIP_ANALYSES` for analyses.
Use `FALLOW_ONLY_RULES` and `FALLOW_SKIP_RULES` for rule codes or groups.
For example, use `unused-export` for one rule or `cycles` for the cycle group.
To keep the v3 dependency checks, set
`FALLOW_ONLY_RULES=unused-deps,misplaced-deps`.
Replace `FALLOW_COMMAND=dupes` with `FALLOW_COMMAND=duplication`.
Use `duplication` in analysis lists and in the config.
Read `summary.total_findings` in place of `summary.total_issues`.

Replace `FALLOW_COMMAND=check` with `FALLOW_COMMAND=dead-code`. For
`circular-deps`, use `FALLOW_COMMAND=architecture` and
`FALLOW_ONLY_RULES=cycles`. Set `FALLOW_BASELINE` to one v4 container.

Use `FALLOW_COMMAND=fix` only for previews. Keep `FALLOW_DRY_RUN=true`.
A request to apply fixes stops the job with exit code 2.
Remove `--yes`, `--force` and `--plan` from `FALLOW_ARGS`.
Review the JSON preview. Run `fallow fix --plan <FILE>` separately
on the same revision with the same scope and policy options.

GitLab CI uses `FALLOW_FINDINGS_GATE` (default `"true"`) for default gates.
Set `FALLOW_FAIL_ON_FINDINGS` (default `"false"`) to `"true"` to promote warnings.
Set `FALLOW_REPORT_ONLY=true` to publish findings without enforcing analysis gates.

| Removed GitLab variable | Replacement |
|---|---|
| `FALLOW_ISSUE_TYPES` | `FALLOW_ONLY_RULES`. Use `boundaries` for boundary checks and `policy-violation` for policy. |
| `FALLOW_ONLY` | `FALLOW_ONLY_ANALYSES` |
| `FALLOW_SKIP` | `FALLOW_SKIP_ANALYSES` |
| `FALLOW_FAIL_ON_ISSUES` | `FALLOW_FINDINGS_GATE` |
| `FALLOW_DUPES_MODE` | `duplication.mode` in `.fallowrc` |
| `FALLOW_MIN_TOKENS` | `duplication.minTokens` in `.fallowrc` |
| `FALLOW_MIN_LINES` | `duplication.minLines` in `.fallowrc` |
| `FALLOW_THRESHOLD` | `duplication.threshold` in `.fallowrc` |
| `FALLOW_SKIP_LOCAL` | `duplication.skipLocal` in `.fallowrc` |
| `FALLOW_CROSS_LANGUAGE` | `duplication.crossLanguage` in `.fallowrc` |
| `FALLOW_IGNORE_IMPORTS` | `duplication.ignoreImports` in `.fallowrc` |
| `FALLOW_MAX_CYCLOMATIC` | `health.maxCyclomatic` in `.fallowrc` |
| `FALLOW_MAX_COGNITIVE` | `health.maxCognitive` in `.fallowrc` |
| `FALLOW_MAX_CRAP` | `health.maxCrap` in `.fallowrc` |
| `FALLOW_MAX_FILE_LINES` | `health.maxFileLines` in `.fallowrc` |
| `FALLOW_TOP` | `--top` in `FALLOW_ARGS` |
| `FALLOW_SORT` | `--sort` in `FALLOW_ARGS` |
| `FALLOW_FILE_SCORES` | `--file-scores` in `FALLOW_ARGS` |
| `FALLOW_HOTSPOTS` | `--hotspots` in `FALLOW_ARGS` |
| `FALLOW_TARGETS` | `--targets` in `FALLOW_ARGS` |
| `FALLOW_COMPLEXITY` | `--complexity` in `FALLOW_ARGS` |
| `FALLOW_SINCE` | `--since` in `FALLOW_ARGS` |
| `FALLOW_MIN_COMMITS` | `--min-commits` in `FALLOW_ARGS` |
| `FALLOW_MIN_INVOCATIONS_HOT` | `--min-invocations-hot` in `FALLOW_ARGS` |
| `FALLOW_MIN_OBSERVATION_VOLUME` | `--min-observation-volume` in `FALLOW_ARGS` |
| `FALLOW_LOW_TRAFFIC_THRESHOLD` | `--low-traffic-threshold` in `FALLOW_ARGS` |
| `FALLOW_PRODUCTION_DEAD_CODE` | `production.deadCode` in `.fallowrc` |
| `FALLOW_AUDIT_DEAD_CODE_BASELINE` | `FALLOW_BASELINE` |
| `FALLOW_PRODUCTION_HEALTH` | `production.health` in `.fallowrc` |
| `FALLOW_HEALTH_BASELINE` | `FALLOW_BASELINE` |
| `FALLOW_AUDIT_HEALTH_BASELINE` | `FALLOW_BASELINE` |
| `FALLOW_PRODUCTION_DUPES` | `production.duplication` in `.fallowrc` |
| `FALLOW_DUPES_BASELINE` | `FALLOW_BASELINE` |
| `FALLOW_AUDIT_DUPES_BASELINE` | `FALLOW_BASELINE` |
| `FALLOW_INCLUDE_ENTRY_EXPORTS` | `includeEntryExports` in `.fallowrc` |
| `FALLOW_TYPE_AWARE_PROJECTS` | `typeAware.projects` in `.fallowrc` |
| `FALLOW_TYPE_AWARE_REQUIRE` | `typeAware.require` in `.fallowrc` |

## Mutant ID epochs

Mutation documents version their ID rules separately from `schema_version`.

| `id_epoch` | Operator mutant identity | Compatibility |
|---|---|---|
| 1 or absent | Anchor text, relative byte span and rendered replacement | Historical results remain readable. Inspect and tasks report stale code. |
| 2 | Named owner path, anchor tokens and syntax, relative token range, edit recipe and occurrence before filtering | Current reports, plans, verdicts and joins use this epoch. |

Both epochs include the path and operator. Authored IDs keep their byte-based
inputs. Export, replay, comparison, recheck and verdicts refuse a different
epoch with exit code 2. Regenerate reports and review the new keys before
reusing verdicts. Changing the epoch number alone can associate a verdict
with the wrong edit. See [Mutant ID epochs](mutation-testing.md#mutant-id-epochs).

## V4 migration for MCP and Node

Refresh the tool list when you start the v4 server. The server exposes 15
tools. If you omit `kind` on `analyze`, Fallow runs the combined analysis.
To keep the v3 behavior, set `kind` to `dead-code`.

Use `only_analyses` or `skip_analyses` to choose analyses on combined runs and audits.
A combined run treats `dead-code` and `architecture` as separate reports.
An audit includes architecture in the dead-code check. To check only
architecture in an audit, set `only_analyses` to `["architecture"]`.

Use `only_rules` or `skip_rules` to choose rules on `dead-code`, `architecture`, `duplication` and `health`.
Pass one list per call. Use a report code such as `unused-export` or a group
such as `unused-deps`, `misplaced-deps`, `cycles`, `boundaries` or `suppressions`.
Replace `only` and `skip` on MCP audits with `only_analyses` and `skip_analyses`.
Replace `issue_types` with `only_rules`. Replace
`boundary_violations: true` with `kind: "architecture"` and
`only_rules: ["boundaries"]`. Replace `since` with `changed_since`.
Replace the architecture options `cycles`, `boundaries` and `policy` with
`only_rules`. Use the group `cycles`, the group `boundaries` or the rule
`policy-violation`. Use `onlyRules` for the same change in Node.
To look up a rule, replace `issue_type` with `rule` on `explain`.
For `FALLOW_MCP_INVALID_CANDIDATE_SNAPSHOT`, check the error context
`similar_code.snapshot`. It replaces `inspect_similar_code.snapshot`.

Use the CLI to save a baseline, a regression baseline or a snapshot.
The server rejects `save_baseline`, `save_regression_baseline` and
`save_snapshot`. Review the complete `fix_preview` report. Pass that
report as `plan` to `fix_apply` with the same project and options.
Only `fix_apply` can change source files. The `feedback` tool sends data.

Read the CLI report from `structuredContent`. Check `exit_code` and
`gate_outcomes` for a failed gate. The server does not repeat the verdict
in `warnings`. Offline analyses run in the server. Remove
`FALLOW_BIN` from the server configuration. If an external binary reports
an incompatible `protocol_version`, check the path in
`FALLOW_MCP_PROTOCOL_MISMATCH` and install the matching version. In `fallow schema` and `npm/fallow/capabilities.json`,
use `mcp_tools.tools[].cli_commands` to find the CLI command for each
`kind`. The `cli_command` field gives one example.

### Counts without individual findings

The CLI accepts `--summary` with `--format human` and `--format json` for
the combined run, `dead-code`, `architecture`, `duplication`, `health`,
`flags`, `audit` and `security`. For other formats, remove `--summary`
or choose one of these two formats. An unsupported combination exits 2.

JSON keeps the report kind, counts and gate outcomes. Summary reports
omit the individual findings and detail tables. A missing list does not
mean that the report is clean. Read `summary.total_findings`,
`total_flags` for flags or `summary.security_findings` for security.
The gates and exit code use the full report. Audit keeps the counts of
introduced and inherited findings. For dead code, architecture, duplication
and health, `--group-by` adds counts for each group.

In MCP and Code Mode, set `summary: true` on any `analyze` kind, on
`audit` with kind `report` or `brief`, or on `security`. The Node
`analyze` and `audit` functions accept the same option. For example,
`analyze({kind: "health", summary: true})` returns the counts without
the list of functions. Omit the option to get the full report.

To keep the 3.59 output, both modes of `fallow migrate v4` remove
`--summary` from JSON and other machine output commands that ignored
it. They also remove it from `flags` and `audit` for human output.
They keep it for security in human and JSON output and for ungrouped
human analysis reports that showed counts in 3.59. With `--group-by`
and human output, the migration removes `--summary` for dead code,
architecture and duplication. It keeps the flag for health. The combined
run in 3.59 showed both findings and counts. Check the migration note
for that case or when a variable selects the format.

### MCP file arguments

Use `file` for one file and `files` for an array of files. Code Mode uses
the same arguments for the calls it exposes. The server rejects the old
names and gives the replacement.

| Tool and operation | Previous argument | V4 argument |
| --- | --- | --- |
| `inspect` with `kind: "impact-closure"` | `path` | `file` |
| `inspect` with `kind: "file"`, `"export"` or `"impact-closure"` | `workspace` | Remove this argument. Only `kind: "target"` accepts it for analysis evidence. Consumer traces follow references across the project. |
| `trace` with `kind: "import-path"`, `"error"`, `"dependency"` or `"clone"` | `workspace` | Remove this argument. All trace kinds run across the project. |
| `analyze` with `kind: "dead-code"` or `kind: "architecture"` | `file` | `files` |
| `project` with `kind: "suppressions"` | `file` | `files` |
| `security` | `paths` | `files` |
| `similar_code` with `kind: "find"` | `paths` | `files` |
| `project` with `kind: "info"` | `files: true` | `sections: ["files"]` |

For project information, `sections` can include `entry_points`, `files`,
`plugins` and `boundaries`. Replace the four boolean parameters with one
list, for example `sections: ["entry_points", "plugins"]`. Omit `sections`
to get the default report. Mutation plans accept files and directories
in `paths`.

### MCP calls

For health reports, MCP and Node now omit findings when you set
`summary: true`. Remove this option to keep the full report when you
move from `check_health` to `analyze` with `kind: "health"`.

| V3 tool | V4 call |
| --- | --- |
| `analyze` | `analyze` with `kind = dead-code` |
| `audit` | `audit` with `kind = report` |
| `check_architecture` | `analyze` with `kind = architecture` |
| `check_changed` | `analyze` with `kind = dead-code` and `changed_since` |
| `check_health` | `analyze` with `kind = health` |
| `check_runtime_coverage` | `coverage` with `kind = summary` |
| `code_execute` | `code_execute` with the v4 host names |
| `decision_surface` | `audit` with `kind = decision-surface` |
| `fallow_explain` | `explain` with `rule` |
| `feature_flags` | `analyze` with `kind = flags` |
| `find_dupes` | `analyze` with `kind = duplication` |
| `find_similar_code` | `similar_code` with `kind = find` |
| `fix_apply` | `fix_apply` with `plan` from `fix_preview` |
| `fix_preview` | `fix_preview` |
| `get_blast_radius` | `coverage` with `kind = blast-radius` |
| `get_cleanup_candidates` | `coverage` with `kind = cleanup-candidates` |
| `get_cloud_deployment_changes` | `coverage` with `kind = cloud-deployment-changes` |
| `get_cloud_review_packet` | `coverage` with `kind = cloud-review-packet` |
| `get_cloud_runtime_context` | `coverage` with `kind = cloud-context` |
| `get_hot_paths` | `coverage` with `kind = hot-paths` |
| `get_importance` | `coverage` with `kind = importance` |
| `get_token_blast_radius` | `analyze` with `kind = health` and `css = true` |
| `guard` | `guard` |
| `impact` | Run `fallow project impact` in the CLI. |
| `impact_all` | Run `fallow project impact --all` in the CLI. |
| `impact_closure` | `inspect` with `kind = impact-closure` |
| `inspect_similar_code` | `similar_code` with `kind = inspect` |
| `inspect_target` | `inspect` with `kind = target` |
| `list_boundaries` | `project` with `kind = boundaries` |
| `list_suppressions` | `project` with `kind = suppressions` |
| `mutation_inspect` | `mutation` with `kind = inspect` |
| `mutation_plan` | `mutation` with `kind = plan` |
| `mutation_tasks` | `mutation` with `kind = tasks` |
| `project_info` | `project` with `kind = info` |
| `recommend` | Run `fallow setup recommend` in the CLI. |
| `security_candidates` | `security` with `candidates = true` |
| `submit_feedback` | `feedback` |
| `symbol_impact` | `trace` with `kind = symbol-impact` |
| `trace_clone` | `trace` with `kind = clone` |
| `trace_dependency` | `trace` with `kind = dependency` |
| `trace_error` | `trace` with `kind = error` |
| `trace_export` | `inspect` with `kind = export` |
| `trace_file` | `inspect` with `kind = file` |
| `trace_import_path` | `trace` with `kind = import-path` |
| `trace_symbol` | `trace` with `kind = symbol` |

Use `explain` with `tool` to read a tool guide. In `code_execute`, use
the names in `code_mode_alias`. For example, replace `fallow.checkHealth({})`
with `fallow.analyze({ kind: "health" })` and `fallow.combined({})` with
`fallow.analyze({})`.

### Node functions

Use `onlyAnalyses` or `skipAnalyses` for analyses. Replace the Node rule
options `only` and `skip` with `onlyRules` and `skipRules`. Use rule codes or groups. The functions return promises. A failed gate returns the
report. Invalid options reject the promise with a `FallowError`.
CommonJS callers that read a removed name get a `FallowRemovedExportError`
with the replacement. Update named ES imports before you run the module.

| V3 function | V4 call |
| --- | --- |
| `computeComplexity` | `analyze({ kind: "health", complexity: true })` |
| `computeHealth` | `analyze({ kind: "health" })` |
| `detectArchitecture` | `analyze({ kind: "architecture" })` |
| `detectBoundaryViolations` | `analyze({ kind: "architecture", onlyRules: ["boundaries"] })` |
| `detectCircularDependencies` | `analyze({ kind: "architecture", onlyRules: ["cycles"] })` |
| `detectDeadCode` | `analyze({ kind: "dead-code" })` |
| `detectDuplication` | `analyze({ kind: "duplication" })` |
| `detectFeatureFlags` | `analyze({ kind: "flags" })` |
| `detectSimilarCode` | `similarCode(options)` |

Replace a Node option such as `unusedFiles: true` with
`onlyRules: ["unused-file"]` on `kind: "dead-code"`. An empty `onlyRules` list
reports no findings. An empty `skipRules` list keeps the defaults.
Use the same codes and groups as the CLI.

In Rust, replace `filters` with `selection`. Use `Selection::Default`,
`Selection::Only(set)` or `Selection::AllExcept(set)` with a `RuleSet`.

## Coverage extension

The default CLI runs coverage in process. A minimal CLI looks for a signed
`fallow-coverage` beside the host. The default extension build includes
interactive coverage and license commands. Use
`cargo build -p fallow-coverage-runner --no-default-features` to build only
the Wire provider without the analysis backend. Both builds accept `--wire`.

Health, audit and security send a scoped function inventory on
`runtime-coverage/1`. File inspection uses `cloud-inspect/1`. Each Wire v1
request and reply uses a SHA-256 checked UTF-8 JSON stream of at most 256 MiB.
The host waits up to 30 minutes. The provider verifies the license and the
signature of `fallow-cov` before it starts that sidecar. The host sends no
license in the inventory.

## Connect extension

Default builds include `ci`, `cloud`, `feedback`, `telemetry`, and the type-aware
installer through `connect`. Root help and the CLI reference group the first four
commands under `Extensions`. The `network` feature remains an alias. A minimal
build forwards these commands to a signed, version-matched `fallow-connect`
beside the host. It runs no telemetry or update hook on exit. The local
`ci-template` and `type-aware status` commands remain available without Connect.

## V4 rule and analysis lists

Version 4 removes `--only`, `--skip` and the individual rule flags. A removed
option exits with code 2 and gives the replacement. Run `fallow migrate v4`
to preview edits to scripts and CI files. Review each note before you use
`--write`. To replace several flags in one command, combine their rule codes
in one list, for example `fallow dead-code --only-rules unused-export,unused-type`.
The inventory commands `fallow architecture --shared-state` and
`fallow project boundaries` stay available.

Use `--only-analyses` or `--skip-analyses` to choose analyses on the bare run,
`audit` and `config show --resolved`. Use `config baselines prune --only-analyses` to limit
the baseline kinds. On `dead-code` and `architecture`, use `--only-rules` or
`--skip-rules`. Each pair is mutually exclusive. Repeat the option or separate
names with commas.

Use the exact code from `findings[].rule` for one rule. For example,
`fallow dead-code --only-rules unused-dev-dependency` selects only the
development dependency check. These groups select multiple rules.

| Command | Group | Codes |
|---|---|---|
| `dead-code` | `unused-deps` | `unused-dependency`, `unused-dev-dependency`, `unused-optional-dependency` |
| `dead-code` | `misplaced-deps` | `type-only-dependency`, `test-only-dependency`, `dev-dependency-in-production` |
| `dead-code` | `suppressions` | `stale-suppression`, `missing-suppression-reason` |
| `architecture` | `cycles` | `circular-dependency`, `re-export-cycle`, `package-cycle` |
| `architecture` | `boundaries` | `boundary-violation`, `boundary-coverage`, `boundary-call-violation` |

An empty `--only-rules=` selects no rules. An empty `--skip-rules=` excludes
none. Rust callers can pass the result of `resolve_rule_names` to
`Selection::Only` or `Selection::AllExcept` in either options struct.

## V4 migration for dependency selectors

Use `fallow dead-code --only-rules unused-deps,misplaced-deps` to keep the v3
selection. Use `--only-rules unused-deps` for unused packages alone.

Use `kind: "dead-code"`. Pass `onlyRules: ["unused-deps", "misplaced-deps"]`
in Node or `only_rules: ["unused-deps", "misplaced-deps"]` in MCP. For the GitHub Action and
GitLab, use `unused-deps,misplaced-deps` in `only-rules` and `FALLOW_ONLY_RULES`,
respectively.

When a run selects unused packages without misplaced packages, the JSON field
`misplaced_dependencies_hidden` counts enabled placement findings in scope
before baselines and finding ID selection. The count includes zero and does
not affect the gate. If saved regression counts include misplaced packages,
the narrower comparison exits 2. Use both groups or save a new baseline with
`--only-rules unused-deps` alone. See [#4114](https://github.com/fallow-rs/fallow/issues/4114).

## Architecture reports in v4

[`fallow dead-code` excludes architecture findings](https://github.com/fallow-rs/fallow/issues/3293).
A cycle, boundary violation or rule pack violation cannot fail its findings
gate, even with `--fail-on-findings`. To keep these checks in CI, run
`fallow architecture` as a separate step or use bare `fallow`. In a combined
report, read both `dead_code` and `architecture`. Each has its own findings,
rule counts and total. Audit and health still use the full analysis.

| Removed option on `dead-code` | Replacement command |
|---|---|
| `--circular-deps` | `fallow architecture --only-rules circular-dependency` |
| `--re-export-cycles` | `fallow architecture --only-rules re-export-cycle` |
| `--package-cycles` | `fallow architecture --only-rules package-cycle` |
| `--boundary-violations` | `fallow architecture --only-rules boundaries` |
| `--policy-violations` | `fallow architecture --only-rules policy-violation` |

For the GitHub Action, set `command: architecture` and `only-rules: cycles`.
For GitLab, set `FALLOW_COMMAND: architecture` and `FALLOW_ONLY_RULES: cycles`.

`fallow migrate v4` prints a note for each `dead-code` call that reported all
issue types. The note has the file, the line and the `fallow architecture`
command with the options that both commands have. There is no note when the
same script or CI job also runs `fallow architecture` or a bare `fallow`
command. The migration does not add the command. For a `dead-code` call that
another program starts, such as `timeout 300 fallow dead-code`, and for a call
in program code, the migration prints a required step with each location. The
step has the `--root` and `--config` options of the call. The migration prints
no step when `fallow architecture` always runs in the same script or in the
steps of the same job.

The two commands share the `dead_code` findings baseline and the `dc1`
keys. A full baseline still covers both commands. Regression counts follow
the selected report, so one mixed regression baseline works for both commands.
A dead-code run ignores the architecture counts of the file. An architecture
run compares only these counts. The tolerance applies to each of the two
comparisons. A save replaces all finding counts in the file. Save the new
counts of the two commands in separate files, for example with
`fallow architecture --save-regression-baseline architecture.json`.

## What is stable

These interfaces are covered by semver. Breaking changes require a major version bump:

### Configuration format

**Config paths above `--root` in v4** ([#6708](https://github.com/fallow-rs/fallow/issues/6708))

- **Before v4**, a run with `--root packages/app` read a repository config
  from the package directory. The glob `src/generated/**` excluded files in
  the package. The glob `packages/app/src/generated/**` missed them.
- **In v4**, project paths use the directory of the config file, whether
  Fallow finds the file or you select it with `--config`. Only the second
  glob excludes those files, from either root. An inherited preset uses the
  same base as the file that loads it. A glob such as `**/*.test.ts` still
  applies in each package. If the config directory does not contain the
  analysis root, paths use the analysis root.
- Automatic plugin discovery uses the same base as `plugins`. With a
  repository config, both runs read the repository's `.fallow/plugins/`
  and `fallow-plugin-*` files. A package run reports one `plugin-files-ignored`
  warning for package plugins that the config does not load. To keep them,
  list their paths in `plugins` relative to the config directory.
- Globs in `framework[]` have the folder of each active package as their
  base, like the globs of a plugin file. The glob `src/routes/**/*.ts`
  matches the routes of the package from either root. A glob that starts
  with the path of the package, such as `packages/app/src/routes/**/*.ts`,
  matches the same files.
- The paths in a rule pack (`files`, `exclude`, `allowedFiles` and the
  `module` of a factory or a proof type) and the patterns of the `codeowners`
  file are relative to the directory of the config file. A rule for `packages/app/src/**` checks the same
  files from either root. Fallow warns when a `files`, `exclude` or
  `allowedFiles` glob matches only relative to the package.
- Each run stores its own state. The paths in `baselines.deadCode`,
  `baselines.health`, `baselines.duplication` and `cache.dir` stay relative
  to the analysis root. A package and its repository use separate files.
- Use `--explain` to list globs that cannot match under the selected root.
  `fallow migrate v4` reports affected invocations. Both migration modes
  leave the paths unchanged because one file can serve several roots.
  Run the migration in the config directory to upgrade the shared file.
  For each package command that uses saved baselines, the migration
  lists the command to run, such as `fallow migrate v4 --root packages/app`.
  A package run also upgrades its regression files and leaves the shared
  config in place.
  `fallow fix` writes `ignoreExports` paths from the same base as the loader.

- **Config file names**: static configs `.fallowrc.json`, `.fallowrc.jsonc`, `fallow.toml`, `.fallow.toml`; opt-in code configs `fallow.config.ts`, `fallow.config.mts`, `fallow.config.js`, `fallow.config.mjs`. In 4.x, unset CLI trust skips discovered code configs with an opt-in notice and preserves existing static-config discovery. Passing `--code-config allow` or `FALLOW_CODE_CONFIG=allow` evaluates code configs; `--code-config deny` or `FALLOW_CODE_CONFIG=deny` fails with exit code 2 (`FALLOW_CODE_CONFIG_UNTRUSTED`). Non-CLI hosts (LSP, MCP, Node, Rust API) default to `deny`.
- **All documented config fields**: `minimumVersion`, `extends`, `ignorePatterns`, `ignoreWorkspaces`, `ignoreFindings`, `rules`, `overrides`, `entry`, `supportEntry`, `ignoreDependencies`, `ignoreCommandEntries`, `ignoreExports`, `ignoreExportsUsedInFile` (boolean or per-rule object), `testOnlyExports.includeTypes`, `keepExportTags`, `ignoreDecorators`, `unusedComponentProps` (with `ignorePattern`), `circularDependencies` (with `ignoreLazyImports` and `allow`), `effect` (with `schemaExportsAsTypes`), `includeEntryExports`, `showCascade`, `autoImports`, `duplication`, `audit`, `baselines` (with `deadCode`, `health` and `duplication`), `cache`, `fix`, `production` (boolean form `production: true` or per-analysis form `production: { deadCode, health, duplication }`), `framework`, `workspaces` (with `patterns`, `changedSince` and `settings`; each `settings` entry takes `ignoreDependencies`, `includeEntryExports` and `ignorePluginEntries`), `markupExtensions`, `plugins`, `rulePacks`, `bannedDependencies`, `boundaries` (including `boundaries.preset`, `boundaries.coverage`, and `boundaries.calls`)
- **Duplication triage fields**: `duplication.near` enables opt-in function-level near-miss detection. `duplication.ignoredClones` accepts normalized `<fingerprint>:<instance_count>` keys and resurfaces a reviewed group when its token content or occurrence count changes.
- **Rule names and severity values**. Use the singular kebab-case rule ID,
  such as `unused-file` or `unused-export`, with `error`, `warn` or `off`.
  Use `fallow schema rules` to find IDs with `configurable: true`.
  The v3 keys `unused-files` and `unused-exports` are invalid in v4.
- **Extends and overrides semantics**: merge behavior, glob matching, override precedence, `npm:` prefix resolution, `https://` URL resolution
- **`ignoreFindings` semantics**: patterns are validated as project-root-relative globs, leading `!` patterns keep reportable exceptions, source-owned dead-code findings with multiple owners are hidden only when every owner matches, and architecture, policy, suppression-hygiene, and framework-correctness findings remain visible, as do manifest-owned findings that no source file owns (unused dependencies, unused dev and optional dependencies, catalog entries, and dependency overrides). An unlisted dependency is source-owned by its import sites, so it is hidden only when every import site matches. The opt-in React health signals are source-owned too, so they are hidden as well: a thin wrapper by its component file, a duplicate prop shape by the file of the component the finding is emitted for (siblings keep their own findings and still list the hidden component in `sharing_components`), and a prop-drilling chain only when every hop file matches. Security candidates and their blind-spot metadata (`fallow security` findings, unresolved-callee diagnostics, and unresolved-edge counts) are never hidden by `ignoreFindings`: a path glob must not silence a leak candidate or turn an unresolved blind spot into a clean bill
- **Rule groups in v4** ([#5336](https://github.com/fallow-rs/fallow/issues/5336)).
  Both `rules` and `overrides[].rules` accept group keys such as `complexity`
  and `boundaries`. See `rule_groups` in the output of `fallow schema`.
  Use `boundaries` to set one severity for all three boundary rules.
  For separate severities, set `boundary-violation` for imports,
  `boundary-call-violation` for calls and `boundary-coverage` for files outside all zones.
  The migration copies the v3 `boundary-violations` severity to all three rules.

  An unknown key in either rule map stops the run with exit code 2.
  For a rule that requires a newer release, set `minimumVersion` to that release.
  Fallow checks the version before it checks the rule names.
- **Unknown config keys and version skew**: an unrecognized key fails the run with exit 2, so a plausible-but-wrong `ignorePaths` cannot silently do nothing where `ignorePatterns` was meant. That strictness makes a NEW config field a coordinated upgrade: a runner on an older version fails on the commit that adds the field, not on the upgrade that would explain it. `minimumVersion` names the floor a config is written for, as `MAJOR.MINOR.PATCH`. A binary below it stops with a message naming both versions and the upgrade, before reporting any field it does not recognize, so the shared-config case reads as version skew rather than as a typo. It is inherited through `extends`, so a monorepo base config can declare the floor once. At or above the floor an unknown key still fails: there the key really is a typo. The field is optional and changes nothing when absent.
- **Config file syntax**: both `.fallowrc.json` and `.fallowrc.jsonc` are read as JSONC, so comments and trailing commas are accepted in either file. The published config schema (`schema.json`) states that with the `allowComments` and `allowTrailingCommas` keywords the JSON language service defines, so editors validate the same dialect the loader accepts. They are annotations: fallow never reads them back, and a validator running in a strict mode that rejects unknown keywords should be configured to allow them. Loose JSONC extensions (unquoted keys, single-quoted strings, missing commas, hexadecimal numbers, unary plus) stay rejected so config files remain portable to other JSONC tooling.
- **Inline suppression comment syntax**: `fallow-ignore-next-line`, `fallow-ignore-file`, and the `code-duplication` range pair `fallow-ignore-start` / `fallow-ignore-end`

### JSON output schema

Use the [output schema](output-schema.json) for v4 field names and report shapes.
In v4, read `findings[].rule` in a full dead-code report.
A v4 report has no arrays such as `unused_exports[]`. A script that reads
them can find nothing and pass without a check.
A v4 baseline file has `version: 4`. The categories of a v3 baseline are in
the section of their analysis, not at the top level.
The compatibility notes below also record v3 changes.
References to `check`, arrays such as `unused_exports[]` and earlier schema
versions describe those releases.

- **React hook and prop weight removed from cognitive complexity** ([#6653](https://github.com/fallow-rs/fallow/issues/6653)): `FunctionComplexity::cognitive` no longer adds weight for React hook calls (`hook-density`) or destructured prop count (`prop-count`). Cognitive complexity scores only stay equal or go down, so existing complexity findings on React components can disappear. A saved health baseline can keep entries that no longer match any reported finding until you refresh or prune the baseline. `react_hook_count`, `react_hook_profile`, `react_prop_count`, and `react_jsx_max_depth` remain as descriptive fields, and the `hook-density` and `prop-count` kinds remain in `ComplexityContributionKind` for schema compatibility. `HEALTH_SCORE_FORMULA_VERSION` moves from 3 to 4 so score trends do not emit a delta across this change; raw metric trends remain available. `react_hook_profile` adds the additive optional `builtin` count (omitted when zero) for built-in React hooks such as `useRef`, `useContext`, and `useId`; `useReducer` counts under `state`, and `useLayoutEffect` and `useInsertionEffect` count under `effect`. No `schema_version` moves.

- Formula version 3 corrects the health score hotspot penalty to use files
  whose hotspot score reaches 50. Snapshot schema 12 adds optional
  `score_formula_version` metadata, also exposed on a trend's `compared_to`
  point. Older snapshots deserialize without a known formula. Historical
  scores and raw metric comparisons remain available. A score delta requires
  two present scores with known, equal formulas. The report `schema_version`
  is unchanged because the metadata is optional and `health_score` already
  includes its own `formula_version`.

- **Whitespace is not part of the JSON contract**: consumers must parse JSON
  rather than compare or split raw text. `--format json` emits compact JSON by
  default, while global `--pretty` selects indented presentation. Both forms
  carry the same values and end with exactly one line feed. This presentation
  choice does not change `schema_version`.

- **The `--lean` profile is a separate, opt-in shape** ([#3992](https://github.com/fallow-rs/fallow/issues/3992)):
  global `--lean` trims the JSON of `fallow dead-code`, `fallow health` and the
  bare combined run for agent context. A lean document adds the root field
  `profile: "lean"` and validates against `LeanOutput` in
  `docs/output-schema.json`, not against the full envelope of its `kind`. It
  leaves out empty arrays and zero dead-code `summary` counts, keeps one
  `workspace_diagnostics` entry per `kind` with a `count` (absent when the
  kind has one entry), keeps the first 10 rows of `hotspots`, `file_scores`
  and `large_functions` (all rows with `--full-tables`) with a
  `<table>_omitted` count, and follows `fallow health --top`: the analysis
  cuts those tables first, so a table that `--top` cut has no
  `<table>_omitted` count and `--full-tables` cannot be combined with `--top`,
  and moves the most common text of each action `type` to
  `_meta.actions[<type>]`. An action without `description`, `note` or
  `comment` reads that field from `_meta.actions`. The profile keeps
  `schema_version`, and it does not change `schema_version`: the stability
  rules of this section apply to the full shape, which every run without
  `--lean` writes. Every other command rejects `--lean`, and
  `fallow report --from` refuses a lean document. The MCP server and the programmatic API do
  not use the profile. `LeanOutput` is not a branch of the root
  `FallowJsonOutput` union, so typed consumers of the full shape do not
  change. `LeanOutput` is in the JSON Schema only: nothing in the root union
  references it, so the generated TypeScript does not emit it.

- Each Fallow report has integer `protocol_version` and `schema_version` fields.
  Both start at 1. The root `type_aware` object records `enabled` and `version`.
  Gate and request outcomes, workspace diagnostics and baseline staleness
  are root fields when applicable. Reports with multiple sections key
  baseline staleness by section name.
- The response of the MCP tool `code_execute` has the same header:
  `kind: "code-execute"`, `protocol_version: 1` and `schema_version: 1`.
  In version 3, `schema_version` was the string `mcp-code-execute/v1`, and the
  other two fields were absent. This applies to a result and to a
  failed snippet. A call with invalid arguments or a refused root returns the
  error body that all MCP tools share.
- The response of `inspect` with `kind: "query"` (and
  `serialize_graph_query_programmatic_json`) carries the same report header:
  `kind: "graph-query"`, `protocol_version: 1`, `schema_version: 1`, `exit_code: 0`,
  and `results: [{ op, data }]`. Invalid operations, unknown filter keys,
  non-object parameters, and unknown target paths for `graph.importers` or
  `graph.imports` fail with `FALLOW_INVALID_QUERY`.
- Analysis sections use `dead_code`, `architecture`, `duplication` and `health`.
  Each `findings` entry has a singular `rule`, a `finding_id`, a `severity`,
  a `location`, an `actions` array and rule-specific `details`. The optional
  `attribution` object is reserved for change attribution. Use
  `summary.by_rule` for counts. Group entries use the same finding shape.
  The other counts in `summary` cover only the rules of the command. A
  `dead-code` report has no count for cycles, boundaries or policy, and an
  `architecture` report has no count for a dead-code rule.
  The `_meta` object carries abstention flags.
- See `docs/output-schema.json` for the fields of each variant. The saved
  report reader also accepts known v3 envelopes without a protocol header.
- **Volatile fields**: exactly three fields may differ between two runs of the same command over the same commit: `elapsed_ms` (a measured duration), `head_sha` (the base snapshot's own commit, which moves when the working tree commits between runs), and `_meta.telemetry.analysis_run_id` (a per-run identifier by construction). Everything else in a report is reproducible: rerun the same command on the same commit and the remaining bytes are identical, whatever thread count the run used. This is the contract the repository's determinism gates enforce, and `strip_volatile_fields` in `crates/cli/tests/common/mod.rs` is the single helper they strip with: it removes the two fields named in `VOLATILE_REPORT_FIELDS` at any depth, plus the nested `_meta.telemetry.analysis_run_id`. A field that starts moving between runs is a bug, not a new volatile field.
- A breaking change to an envelope increments its schema version.
  A breaking change to the shared contract increments the protocol version.
  An optional field can be added without an increment. One field is an explicit exception to the enum-value rule above: `workspace_diagnostics[].kind` is an OPEN set. A new diagnostic kind may be added without bumping any envelope, because a diagnostic is advisory, is omitted when the run records none, and never changes an exit code, so a consumer that does not recognise a kind can ignore the entry and lose nothing. `docs/output-schema.json` still enumerates every kind fallow can currently emit, so a consumer validating against a PINNED older copy of the schema will reject an entry carrying a newer kind: validate against the schema shipped with the version you run, and treat an unknown `kind` as "some diagnostic" rather than an error. This is the same tolerate-unknown-values contract `duplication.clone_groups[].demotion_reason` documents. Kinds added under this exception, without a bump, are `source-nesting-too-deep`, which reports a file that nests brackets past the parser cap or needs more stack than fallow reserves, so it was not parsed (such a file was a `source-parse-degraded` entry before), carrying `limit`, `workspace-glob-outside-root`, which reports a workspace entry that fallow skipped because it is absolute or its `..` segments lead above the project root, carrying `pattern`, `workspace-pattern-dir-missing`, which reports a positive workspace pattern whose directory does not exist, carrying `pattern`, `nested-project-root`, which reports a directory with its own `pnpm-workspace.yaml` that fallow analyzes as an independent workspace, `bun-lockb-override-resolution-skipped` ([#2358](https://github.com/fallow-rs/fallow/issues/2358)), `malformed-pnpm-workspace-yaml` ([#2148](https://github.com/fallow-rs/fallow/issues/2148)), `skipped-source-dotdir` ([#461](https://github.com/fallow-rs/fallow/issues/461)), `source-parse-degraded`, which reports a source file that was read but did not parse cleanly, carrying `error_count` and `panicked`, `node-modules-missing`, which reports a project with no installed dependency tree (package `exports` and conditional exports cannot be read, plugins that activate on an installed package stay inactive, and dependency classification degrades), `excluded-by-default-ignore` ([#2638](https://github.com/fallow-rs/fallow/issues/2638)), which reports candidate source files one of fallow's built-in discovery ignore patterns removed from the walk, carrying `pattern`, `file_count`, and `directory_count`, and `boundaries-not-configured` / `rule-packs-not-configured`, which report that a detector's zero violation count comes from nothing being configured rather than from nothing being found. Those last two are the unconfigured zero only: a project that sets `boundary-violation` or `policy-violation` to `off` chose that silence and is not reported. That last kind is reported only: a degraded parse never withholds a finding, because oxc also reports recoverable errors for valid syntax newer than the parser, so gating on it would mute real results project-wide. The unmatched ignore list entries of issue [#5167](https://github.com/fallow-rs/fallow/issues/5167) are kinds of this open set too, each carrying `pattern`: `ignore-exports-file-unmatched`, `ignore-exports-name-unmatched` (also `file` and `export`), `duplication-ignore-unmatched` and `health-ignore-unmatched`. The kind `override-files-unmatched` of issue [#5227](https://github.com/fallow-rs/fallow/issues/5227) is in this open set too: an `overrides[].files` glob that matches no project file, carrying `pattern`, `files`, `rules` and `reason` (`glob-unmatched`, `directory`, `path-not-found` or `not-a-path`, an open token set). The kinds `entry-pattern-unmatched`, `support-entry-pattern-unmatched` and `dynamically-loaded-pattern-unmatched` of issue [#8147](https://github.com/fallow-rs/fallow/issues/8147) are in this open set too, each carrying `pattern`: an `entry`, `supportEntry` or `dynamicallyLoaded` pattern of the config that matches no project file. A `--production` run reports none of the three. The run notices are kinds of this open set too: `inert-flag` (a flag without effect, carrying `flag`, `analysis`, `reason` and an optional `key`), `config-load-fell-back` (`error`), `config-file-shadowed` (`used` and `ignored`), `config-file-name-unrecognized` (`name`, a near-miss config file name in the root that discovery does not read), `unknown-security-category` (`id`), `env-value-ignored` (`name`, never the value) and `audit-base-tsconfig-unresolved` (`finding_count`; `path` is the tsconfig that did not load at the audit base, and the audit counts these `unused-type` findings as inherited). `inert-flag` and `unknown-security-category` do not set `degrades_analysis`. The `fallow audit` envelope carries the run notices in an optional root `workspace_diagnostics` array, which is absent when the run has no notice, so the envelope keeps its `schema_version`.
- **Threshold override comments** ([#4898](https://github.com/fallow-rs/fallow/issues/4898)): a `// fallow-override-threshold-next-line maxCognitive=40 maxCrap=45 -- <reason>` comment sets the health ceilings of the function on the next line. The health report may carry two additive optional arrays: `inline_threshold_overrides` (one row per comment and dimension, with `path`, `comment_line`, the optional `function`, `line` and `col`, and the `status` values of `threshold_overrides`) and `inline_threshold_override_problems` (comments with a problem, with `path`, `line`, `problem` and the optional `token`). A finding that a comment ceiling applies to carries the optional `override_comment_line` and the existing `threshold_source: "override"`. The `threshold_overrides` array and its required `override_index` do not change, so a project without the comment gets a byte-identical wire shape and no `schema_version` moves. The new config key `health.inlineThresholdOverrides` (default `true`) turns the comment form off. An older fallow version reads the comment as an ordinary comment, so the finding stays visible there. The `added-suppression` diff-risk rule of `fallow audit` reports a new comment.
- **`proof-producer` rule kind** ([#6068](https://github.com/fallow-rs/fallow/issues/6068)): rule packs accept the kind `proof-producer` with `factories`, and the producer fields `uniqueKinds` and `strictProvenance`. `gdp-proof-producer` keeps its behavior: it reports duplicate kinds only when the rule sets `uniqueKinds: true`. Violations of a `proof-producer` rule report `kind: "proof-producer"`. Adding `"proof-producer"` to the required `PolicyRuleKind` enum bumps `CHECK_SCHEMA_VERSION` from 12 to 13, `ARCHITECTURE_SCHEMA_VERSION` from 3 to 4, and `REVIEW_BRIEF_SCHEMA_VERSION` from 16 to 17. `AUDIT_SCHEMA_VERSION` and `COMBINED_SCHEMA_VERSION` stay unchanged. Older fallow versions reject the new kind and fields at config load.
- **Exported provers and `tsconfig.json` soundness of proof rules** ([#6069](https://github.com/fallow-rs/fallow/issues/6069)): proof producer rules accept `noExportedProvers`. A `gdp-proof-producer` rule reports exported provers by default, so a project that exports a `defineProof` result gets new findings. Set `noExportedProvers: false` to keep the earlier findings. Each proof producer rule also reports `strictNullChecks` and `strictFunctionTypes` when a governing `tsconfig.json` turns them off. The findings use the existing `policy-violation` shape and rule kinds, so no schema version changes. Older fallow versions reject `noExportedProvers` at config load.
- **Forged proof types** ([#6069](https://github.com/fallow-rs/fallow/issues/6069)): proof producer rules accept `noProofForging` and `proofTypes`. A `gdp-proof-producer` rule reports forged proof types by default, so a project that asserts a proof type outside `allowedFiles` gets new findings, with `matched` `forged proof <type> (<form>)`. Set `noProofForging: false` to keep the earlier findings. `noExportedProvers` now also reports `export default defineProof(...)` and provers of a factory that the same module declares, and no longer reports a `let` binding. The findings use the existing `policy-violation` shape and rule kinds, so no schema version changes. Older fallow versions reject `noProofForging` and `proofTypes` at config load.
- **Top-level `bannedDependencies`**: the top-level `bannedDependencies` config key accepts a list of package patterns or a map from pattern to reason string or structured rule object (`reason`, `replacement`, `severity`, `files`, `exclude`, `zones`, `workspaces`, `allowWorkspaces`, `sections`, `ignoreTypeOnly`). Violations report in `policy_violations[]` with `pack: "banned-dependencies"` and `kind: "banned-dependency"`. Adding `"banned-dependency"` to the required `PolicyRuleKind` enum bumps `CHECK_SCHEMA_VERSION` from 11 to 12, `ARCHITECTURE_SCHEMA_VERSION` from 2 to 3, and `REVIEW_BRIEF_SCHEMA_VERSION` from 14 to 15. `AUDIT_SCHEMA_VERSION` and `COMBINED_SCHEMA_VERSION` stay unchanged because their embedded sections carry their own `schema_version`. Older fallow versions reject `bannedDependencies` as an unknown config key, so pair it with `minimumVersion`.
- **Boundary public entry files** (#4760): a boundary zone can set `publicFiles` to a list of globs. A `boundary_violations[]` entry may then carry two additive optional fields: `reason` (`internal_file`) and `public_files`. The output omits `reason` for a zone-rule finding (`disallowed_zone`), so a project without `publicFiles` gets a byte-identical wire shape, and no `schema_version` moves. Treat an absent `reason` as `disallowed_zone`. The zone entries of `fallow project boundaries --format json` may carry a `public_files` array of globs.
- **Namespace escapes** ([#5054](https://github.com/fallow-rs/fallow/issues/5054)): the new rule `namespace-escapes` is `off` by default. When a config or the `--only-rules namespace-escape` selector turns it on, the `dead-code` and `check` envelopes (grouped included) may carry an additive optional `namespace_escapes[]` array. Each entry has `path`, `line`, `col`, `local_name`, `module`, `hidden_exports`, `reason` (`whole-object-use`, `re-exported-binding` or `no-member-read`), `actions` and the optional `finding_id`, `introduced` and `effective_severity`. The `summary` object may carry a `namespace_escapes` count. The array and the count are omitted when they are empty or zero, so a run with the rule off gives the same JSON as before. The entries count toward `total_findings`. The rule id is `fallow/namespace-escape` and the suppression token is `namespace-escape`. No `schema_version` moves.
- **Test-only exports** ([#5252](https://github.com/fallow-rs/fallow/issues/5252)): the new rule `test-only-exports` is `off` by default, so a `--ci` gate does not change on upgrade. When a config or the `--only-rules test-only-export` selector turns it on, a default-scope run of `dead-code` and `check` (grouped included) may carry an additive optional `test_only_exports[]` array. Each entry has `path`, `export_name`, `line`, `col`, `test_importers` (`files`, at most 5 root-relative paths, and `remaining`), `colocated_only`, `actions` and the optional `finding_id`, `introduced` and `effective_severity`. The `summary` object may carry a `test_only_exports` count. The array and the count are omitted when they are empty or zero. The entries count toward `total_findings`. A production-scope run never reports the kind, so one export is never in both `unused_exports` and `test_only_exports`. In a production-scope run a `test-only-export` marker is not a stale suppression, and the `--only-rules test-only-export` selector prints a warning on stderr. Only value exports are checked in this version. The shared `actions[].type` enum gains `remove-export-and-tests` and `test-through-interface`, both with `auto_fixable: false`, for the new finding type only. The rule id is `fallow/test-only-export`, the suppression token is `test-only-export` and the `finding_id` prefix is `dc1:test-only-export:`. No `schema_version` moves.
- **Test-only files**: the new rule `test-only-file` is `off` by default, so default output and CI gates do not change on upgrade. When a config or `--only-rules test-only-file` turns it on, a default-scope run may carry an additive optional `test_only_files[]` array and a `summary.test_only_files` count. Each entry has `path`, `test_importers`, `colocated_only`, `actions`, and optional `finding_id`, `introduced`, and `effective_severity`. The array and count are omitted when empty or zero. Entries count toward `total_findings`. A production-scope run reports no `test-only-file` findings, treats `test-only-file` suppressions as non-stale, and warns on stderr when `--only-rules test-only-file` is passed with `--production`. The rule id is `fallow/test-only-file`, the suppression token is `test-only-file`, and the `finding_id` prefix is `dc1:test-only-file:`. No `schema_version` moves.
- **Unconsumed workspace exports**: the new rule `unconsumed-workspace-export` is `off` by default, so default output and CI gates do not change on upgrade. When a config or `--only-rules unconsumed-workspace-export` turns it on, a dead-code run may carry an additive optional `unconsumed_workspace_exports[]` array and a `summary.unconsumed_workspace_exports` count. Each entry has `path`, `package_name`, `subpath`, `target`, `line`, `actions`, and optional `finding_id`, `introduced`, and `effective_severity`. The array and count are omitted when empty or zero. Entries count toward `total_findings`. The rule id is `fallow/unconsumed-workspace-export` and the `finding_id` prefix is `dc1:unconsumed-workspace-export:`. No `schema_version` moves.
- **Unused package imports** ([#6771](https://github.com/fallow-rs/fallow/issues/6771)): the new rule `unused-package-import` is `off` by default, so default output and CI gates do not change on upgrade. When a config or `--only-rules unused-package-import` turns it on, a default-scope dead-code run may carry an additive optional `unused_package_imports[]` array and a `summary.unused_package_imports` count. Each entry has `path`, `package_name`, `specifier`, `target`, `line`, `actions`, and optional `finding_id`, `introduced`, and `effective_severity`. The array and count are omitted when empty or zero, and zero-valued regression baseline counts are omitted. Entries count toward `total_findings`. A production-scope run reports no `unused-package-import` findings and warns on stderr when `--only-rules unused-package-import` is passed with `--production`. The rule id is `fallow/unused-package-import` and the `finding_id` prefix is `dc1:unused-package-import:`. No `schema_version` moves.
- **Missing package targets** ([#6771](https://github.com/fallow-rs/fallow/issues/6771)): the new rule `missing-package-target` is `off` by default, so default output and CI gates do not change on upgrade. When a config or `--only-rules missing-package-target` turns it on, a dead-code run may carry an additive optional `missing_package_targets[]` array and a `summary.missing_package_targets` count. Each entry has `path`, `package_name`, `field` (`"imports"` or `"exports"`), `specifier`, `target`, `line`, `actions`, and optional `finding_id`, `introduced`, and `effective_severity`. The array and count are omitted when empty or zero, and zero-valued regression baseline counts are omitted. Entries count toward `total_findings`. The rule id is `fallow/missing-package-target` and the `finding_id` prefix is `dc1:missing-package-target:`. No `schema_version` moves.
- **Writes outside a transaction** ([#7816](https://github.com/fallow-rs/fallow/issues/7816)): the new rule `write-outside-transaction` is `warn` by default. A project with Prisma or Drizzle transactions can get new findings on upgrade. The default gate does not fail on them, but `--ci` and `--fail-on-findings` do. Set `"write-outside-transaction": "off"` in `rules` to turn the rule off. A dead-code run may carry `findings[]` rows with that rule and a `summary.writes_outside_transaction` count. The `details` object of a row has `path`, `line`, `col`, `callee`, `outer_client`, `transaction_line`, and the optional `transaction_client`, `introduced`, and `effective_severity`. `transaction_client` is absent when the callback parameter is a destructuring pattern, or when another binding hides its name at the write. The count is omitted when it is zero, also in a regression baseline. Entries count toward `total_findings`. The shared `actions[].type` enum gains `use-transaction-client` with `auto_fixable: false`, for the new finding type only. The rule id is `fallow/write-outside-transaction`, the suppression token is `write-outside-transaction`, and the `finding_id` prefix is `dc1:write-outside-transaction:`. No `schema_version` moves.
- **Low-signal tests** ([#6089](https://github.com/fallow-rs/fallow/issues/6089)): the rule `low-signal-tests` was `off` by default when it was added. Its default is now `warn` for three categories (see "Default severity of `low-signal-test` in v4.2"). When the rule is on, a default-scope run may carry an additive optional `low_signal_tests[]` array and a `summary.low_signal_tests` count. Each entry has `path`, `line`, `col`, `category`, `evidence`, `title_path`, `actions`, and optional `finding_id`, `introduced`, `effective_severity`, `test_id`, `test_id_exact` and `table_row`. `test_id` and `test_id_exact` come together ([#6273](https://github.com/fallow-rs/fallow/issues/6273)): `test_id` is the test ID in the format of `fallow mutation` without a Vitest project prefix, and `test_id_exact` is `false` when the ID can differ from the runner ID or the finding covers more than one test. Both are absent when a title is not a literal. `table_row` is the 1-based repeated row of a `duplicate-table-case` finding. The array and count are omitted when empty or zero. Entries count toward `total_findings`. Production mode skips test files and reports no findings. The rule id is `fallow/low-signal-test`, the suppression token is `low-signal-test`, and the `finding_id` prefix is `dc1:low-signal-test:`. Projects that already enable `low-signal-test` without `lowSignalTests.categories` gain three new default categories (`empty-test-body`, `discarded-test-result`, and `no-production-reach`), plus opt-in `unguarded-assertion-loop` (runs only when listed in `lowSignalTests.categories`). No `schema_version` moves.
- **Production mode of a dead-code report**: the `dead-code`, `check` and `architecture` envelopes (grouped included), and the `dead_code` section of the combined and audit envelopes, may carry an additive optional `production` boolean. It is `true` when the dead-code analysis ran in production mode, and the output omits it otherwise. Production mode turns the `unused-dev-dependencies` and `unused-optional-dependencies` rules off, so an empty list does not mean that the run checked them. `fallow report --from` reads the field to set the SARIF rule levels. The CLI, MCP and Node write it. In a run without the dead-code report, the field is in the `architecture` section. No `schema_version` moves.
- **`@expected-unused` and test-only uses** ([#5252](https://github.com/fallow-rs/fallow/issues/5252)): in a default-scope run, an `@expected-unused` export that only test-side files use no longer gives a `stale-suppression` finding. The tag stays stale when a production file uses the export.
- **Audit staged mode**: `fallow audit --staged` audits the staged index. The changed files are the staged changes against HEAD, and the analysis reads each file from the index. Git can give a hook another index through `GIT_INDEX_FILE` (for example `git commit -a`), and the audit reads that index. The JSON output keeps its shape: `base_ref` is `HEAD`. `--staged` with `--base` or `--changed-since` exits 2, and so does a repository without a commit at HEAD. The pre-commit hook of `hooks install --target git` and `init --hooks`, the existing-hook hint and the Lefthook hint now run `fallow audit --staged --quiet --gate-marker pre-commit` instead of an audit against the merge-base with the upstream. Before the first commit, the hook skips the audit and prints one line on stderr. A hook from an older fallow keeps its old command until `hooks install --target git --force` rewrites it.
- **Audit duplication demotion fields**: under `gate: new-only`, an introduced clone group none of whose instances overlap an added line from the run's diff is demoted to inherited (issue #2164). The demotion is observable (issue #2220): the demoted entry in `duplication.clone_groups[]` carries an additive optional `demotion_reason` string (kebab-case, currently `no-added-lines`; further values may be added, so treat unknown values as "some demotion reason"), and audit-family attribution blocks (`fallow audit --format json`, `fallow review --format json`, the MCP `audit` tool) always include an integer `attribution.duplication_demoted` derived from those entries. Demoted groups stay counted in `duplication_inherited`, so `duplication_demoted <= duplication_inherited`. Both fields follow the styling-attribution precedent: additive audit-family JSON, no `schema_version` bump. `fallow duplication --format json` never emits `demotion_reason`.
- **Audit clone regions**: `fallow audit --format json` with a base adds an optional `duplication.clone_regions[]` array and an optional `region` index on each `duplication.clone_groups[]` entry. A region holds the clone groups whose instances overlap. It carries `grade` (`introduced`, `inherited` or `inherited-edited`; further values may be added), `introduced`, `groups`, `instances`, and the optional `accepted_by`, `ignore_hint` and `demotion_reason`. The `attribution.duplication_introduced`, `duplication_inherited` and `duplication_demoted` counts count regions, so one paste that the detector reports as nested groups counts one time. The fields are additive and absent from `fallow duplication --format json`, so no `schema_version` bump.
- **Audit diff-risk section**: `fallow audit --format json` and the MCP `audit` tool may carry an additive optional top-level `diff_risk` object with a `findings` array. Each finding has `rule` (`weakened-tests`, `added-suppression`, `test-only-branch`, `diverged-clone-sibling`, `added-dependency`, or `dropped-mapped-column`), an optional `kind` on `weakened-tests` (`skip-only`, `removed-tests`, `assertion-drop`, `coverage-threshold`, `rule-severity`, or `ignore-pattern`), `path`, an optional `line`, `message`, `evidence`, `severity` (`error` or `warn`), `introduced` (always `true`), an optional `related` array, and `actions` (only `suppress-line`, `suppress-file`, and `suppress-in-config`). A `rule-severity` or `ignore-pattern` finding can be on a Fallow config file in a parent directory of the analysis root, with a `path` that starts with `../`. GitHub and GitLab output join that path with the repository prefix. A `rule-severity` or `ignore-pattern` finding has an empty `actions` array: its severity is the stricter of the base and head `weakened-tests` severity, and a head suppression comment does not hide it. Scoped maintainer approvals (`--approve-config-change` on `fallow audit`, rejected with `--gate-marker agent`, and the GitHub Action `allow-pr-approvals` / `approve-config-changes` inputs) can waive one exact config-locked weakening and record it in the additive optional `diff_risk.approved_changes[]` array (`path`, optional `line`, `kind`, `evidence`, `reason`, `source`, optional `approver`). The `diff_risk` object is absent when the change has neither a diff-risk finding nor an approved config change; when only `approved_changes` is present, `findings` is `[]` and `attribution.diff_risk_introduced` is `0`. Audit-family attribution blocks always include an integer `attribution.diff_risk_introduced`, the length of `diff_risk.findings`, like `duplication_demoted`. An `error` finding fails the verdict and a `warn` finding turns `pass` into `warn`. SARIF adds a run with `automationDetails.id` `fallow/audit/diff-risk/` and rule ids `fallow/<rule>`, and CodeClimate adds issues with the same check names. Compact output adds one `<rule>:<path>:<line>:<evidence>,severity=<severity>[,kind=<kind>]` record for each finding, with line `0` for a finding about the whole file. Markdown output adds a `Fallow: N diff-risk findings` table. The human status line names the diff-risk count. The `rules` config accepts the six rule keys, and the suppression tokens are the rule names. `weakened-tests`, `added-suppression`, `test-only-branch` and `dropped-mapped-column` default to `warn`. `diverged-clone-sibling` and `added-dependency` default to `off`: a check over merged pull requests of public projects showed that most diverged copies differ on purpose. A project that wants the clone findings sets `"diverged-clone-sibling": "warn"`. All of this is additive, so no `schema_version` moves. The audit base snapshot cache moves to version 12 because it now stores clone-group instance locations.
- **Runtime coverage evidence honesty** (2026-12-08): the runtime coverage block of `fallow coverage analyze --format json` and `fallow health --format json` changes three fields. `summary.capture_quality.instances_observed` is optional: Fallow Cloud has no instance count, so a cloud report omits it (it copied `deployments_seen` before). `findings[].evidence.test_coverage` adds the value `unknown` for a finding with no test evidence; a cloud finding reads it from the cloud `covered_by_test` field. `summary.deployments_in_period` is a new optional field with the deployments of the whole period (cloud only). The type change and the new enum value bump the envelopes that embed the block: health 14, audit brief 16 and coverage analyze 4. The audit and combined root versions do not move, because their sections carry their own `schema_version`.
- **Runtime coverage confidence cap** ([#6371](https://github.com/fallow-rs/fallow/issues/6371)): `runtime_coverage.summary` in `fallow coverage analyze --cloud --format json` may carry an additive optional `confidence_cap` object (`max` and `reasons`). The output omits `confidence_cap` when no cap applies or in local mode, so no `schema_version` moves.
- **Audit brief weakening signals** (#3368): the `weakening[]` array of the `audit-brief` envelope shared by `fallow audit --brief --format json` and `fallow review --format json`, and the brief digest embedded in the review walkthrough guide, keeps its keys (`kind`, `file`, `evidence`) and its four `kind` values. The `test-weakened`, `threshold-lowered` and `suppression-added` signals now come from the `diff_risk` findings of the same run, so the two sections agree. `security-check-removed` is unchanged. The `evidence` text is a free string and follows the diff-risk evidence: a skip or focus marker reads `it.skip added`, removed tests read `test cases: 2 -> 1`, fewer assertions read `assertions: 3 -> 1`, an added suppression reads `eslint-disable added`, and a threshold reads `lines: 90 -> 70`. The signals follow the diff-risk scope: a `weakened-tests` or `added-suppression` rule set to `off`, or a matching `fallow-ignore` comment, removes the signal, a test that moved to another changed test file is not a removed test, a threshold signal comes only from a test-runner, coverage or Fallow config file, a suppression signal comes from a source or style file, or from a new ignore entry in the Fallow config (evidence such as `ignorePatterns: + src/a.test.ts`), a `max*` threshold signals when it goes up, and only files under the analysis root (`--root`) give these signals. No key changes, so no `schema_version` moves.
- **Audit brief sink substitution signals** (2026-11-02): the `security-check-removed` kind of the `weakening[]` array of the `audit-brief` envelope (`fallow audit --brief --format json`, `fallow review --format json`, and the brief digest of the review walkthrough guide) now also covers a security sink in a changed non-test source file that the change replaces with a different sink of the same class, or moves out of the static sink view. The classes are code execution (`eval`, `new Function`, `vm.runIn*`, `vm.compileFunction`, `new vm.Script`) and HTML (`innerHTML`, `outerHTML`, `srcdoc`, `srcDoc`, `insertAdjacentHTML`, `setHTMLUnsafe`, `createContextualFragment`, `document.write`, `dangerouslySetInnerHTML`). The `evidence` reads `new Function sink replaced by vm.runInNewContext` or `dangerouslySetInnerHTML sink moved into an object key` (other forms: `into a computed member`, `into an alias`). The `file` of such a signal is root-relative, like the diff-risk signals. The kind set, the keys, and the verdict do not change, so no `schema_version` moves. A consumer that read `security-check-removed` as "a CI file changed" should read the `file` path instead.
- **Audit brief branching block**: the `audit-brief` envelope shared by `fallow audit --brief --format json` and `fallow review --format json`, and the brief digest embedded in the review walkthrough guide, may carry an additive optional `branching` object. It holds `split_in_place`, an array naming each changed file present on both revisions whose branch-point total stayed within `tolerance` while it gained functions and its peak fell, with both sides of all three numbers. Test paths, generated and vendored paths, and files carrying synthetic template units are excluded from that array; their totals still count towards the changeset figures below. The array describes a shape and does not assert that a refactor happened, plus the changeset totals (`branch_points`, `functions`, `peak_unit_cyclomatic`, each with `previous`/`current`/`delta`), a `scope` block (`files_both`, `files_added`, `files_only_in_base`, the test-path split and the largest single file's share), the separate `branch_points_only_in_base` total, a `cognitive` block whose `attributed_to` is absent when cognitive did not fall, the published `tolerance`, and a capped `by_file` list with `by_file_omitted`. There is no changeset-level verdict field. The object is absent when the run had no base snapshot to compare against. It is verdict-neutral: it does not participate in the audit verdict, the exit code, or the pull-request decision surface. Additive optional under the rule above, so no `schema_version` moves. Consumers that pin the exact key set of the brief envelope should widen it by one.
- **Audit cleared complexity block**: the `fallow audit --format json` envelope and the `audit-brief` envelope may carry an additive optional `cleared_complexity` object. Its `functions` array has one entry for each function that had a complexity finding over the cyclomatic or the cognitive threshold on the base revision, has no such finding on head, and has a lower cognitive score on head. Each entry holds `path`, `name`, `line`, `cognitive` and `expanded_cognitive` (each with `previous` and `current`), `inlined_helpers`, `new_helpers` (each with `name`, `line`, `call_sites`, `parameters`, `read_inline`, `writes_to_argument`, `writes_to_outer_binding`, `status_code_return`), `flat_total` and `coupled_helper`. The object also publishes the two thresholds: `flat_total_percent` and `coupled_helper_parameters`. `expanded_cognitive` is the cognitive total with the single-use helpers and the inline callbacks of the function read inline, in one file. The cognitive numbers exclude prop-count and hook-density increments, so they can be lower than the score of the complexity finding. A function that shares its name with another function of the file is not in the array; `not_compared` counts the functions that lost their finding and have no facts on one of the revisions. The entries are facts and not findings: `flat_total` and `coupled_helper` are also true for refactors that reviewers keep. The object is verdict-neutral: it does not take part in the audit verdict, the exit code, SARIF, or CodeClimate. It is absent when the run had no base snapshot or the change cleared no complexity finding. Additive optional under the rule above, so no `schema_version` moves. Consumers that pin the exact key set of either envelope should widen it by one.
- **Audit workspace changes block**: `fallow audit --format json` and the typed audit (`fallow_engine::programmatic::run_audit`, MCP `audit`) may carry an additive optional `workspace_changes` object. It holds `workspace_package_added` and `workspace_dependency_added` arrays of `<manifest>::<name>` keys for added workspace packages and internal workspace dependencies. The output omits each empty list and omits `workspace_changes` when both lists are empty. The runner discovers workspaces from the manifests and `workspaces.patterns`, so the block also appears with `--skip-analyses dead-code`, `--only-analyses duplication`, and `--gate all`. The block is advisory and does not change the verdict, the exit code, SARIF, or CodeClimate. Additive optional under the rule above, so no `schema_version` moves; consumers that pin the exact key set should widen it by one.
- **Audit brief test reach section** (2026-10-13): the `audit-brief` envelope shared by `fallow audit --brief --format json` and `fallow review --format json`, and the brief digest embedded in the review walkthrough guide, may carry an additive optional top-level `test_reach` object. It reports how tests reach each value export whose declaring statement overlaps an added line. It holds `status` (`measured` or `no-tests`), `masking` (`active`, `no-mocks` or `capped`), `total`, a `counts` object with one key per reach class, a capped `exports` list with `exports_omitted`, and per row `file`, `export_name`, `line`, `reach`, `change` and, on `mocked-only` rows, `tests`, `tests_total`, `test_changed` and `mocked_targets`. The object is absent when no diff is known or the diff changes no value export. Expect it on most pull requests that change source code. The `reach` values (`direct`, `transitive`, `mocked-only`, `none`, `none-file`, `framework`) are an OPEN set under the same tolerate-unknown-values contract as `workspace_diagnostics[].kind`: a later version can add a class, and the `counts` keys follow the `reach` values. Treat an unknown `reach` as "needs attention". The section is advisory: it does not change the verdict, the exit code or the pull-request decision surface. Additive optional under the rule above, so no `schema_version` moves. Consumers that pin the exact key set of the brief envelope should widen it by one.
- **Audit brief critical entries section** (2026-12-12, [#6140](https://github.com/fallow-rs/fallow/issues/6140)): the `audit-brief` envelope shared by `fallow audit --brief --format json` and `fallow review --format json`, and the brief digest embedded in the review walkthrough guide, may carry an additive optional top-level `critical_entries` object. It is present only when the run passes `--critical-entry <PATH>`. Its `entries` array has one row for each selector, in flag order. Each row has `selector` and `status` (`measured`, `added_entry`, `removed_entry`, `unresolved`, `unreachable`, `ambiguous` or `not_measured`). The optional fields are `reason` (`no_analysis` or `no_base`), `base_path`, `head_path`, `base_eager_modules`, `head_eager_modules` and `candidates`. A `measured` row also has `added_eager_count`, `added_eager`, `removed_eager_count`, `removed_eager`, `changed_eager_count` and `changed_eager`. Each list holds at most 25 items, and its count field keeps the full number. An `added_eager` item has `path`, `witness` (the paths of one shortest eager import chain from the entry) and an optional `new_edge` (`importer`, optional `line`, `target`). The section is additive and optional, so `REVIEW_BRIEF_SCHEMA_VERSION` stays unchanged.
- **Audit brief test reach e2e runner flag** (2026-10-14): the `test_reach` object of the `audit-brief` envelope may carry an additive optional `e2e_runner` boolean. It is `true` when the project uses an end-to-end test runner (Playwright or Cypress), and it is absent otherwise. The human brief already gave this fact on `none-file` rows. The same change corrects the meaning of `exports[].change`: `new` now means that the file did not export the name at the base of the diff. Before, a one-line edit of an existing export could read as `new`. The wire values do not change. Additive optional under the rule above, so no `schema_version` moves.
- **Mutation logger classification** ([#6141](https://github.com/fallow-rs/fallow/issues/6141)): `MutantLocation` in `fallow mutation --format json`, `fallow mutation --plan --format json`, and `fallow mutation inspect --format json` may carry an additive optional boolean `in_logger_call`. It is `true` for a string literal inside a structured logger call (`*.debug`, `*.trace`, `logger.*`, `log.*`) or a pure removal of one, and omitted when `false`, so no `schema_version` moves.
- **Mutation cache key mode** ([#6946](https://github.com/fallow-rs/fallow/issues/6946)): the new config key `mutation.cacheKey` accepts `bytes` (the default) and `code`. With `code`, the `cache` object of `fallow mutation --format json` carries the additive optional field `source_key` with the value `"code"`. The report omits the field for the default, so the default wire shape does not change and no `schema_version` moves. The key format of the default mode and the format versions of `results.json` and `dry-runs.json` do not change. The Fallow version is a part of each key, as before. Thus the entries stay valid only for the same Fallow version, and an upgrade to a new version makes each entry miss. A change of `mutation.cacheKey` makes the next run execute each mutant again.
- **Authored mutant whole-file overlay execution** ([#6084](https://github.com/fallow-rs/fallow/issues/6084)): all changes are additive. `mutation` `schema_version` stays `"2"`, `mutation-tasks` `schema_version` stays `"1"`, and `mutation-inspect` `schema_version` stays `"2"`.
  - `authored.mutants[].result` adds the optional field `mode` with the value `"overlay"` for whole-file overlay runs. The field is absent for switch runs and in earlier reports.
  - `MutationAuthoredRef` (`authored` on `mutation tasks` items and `mutation inspect` packets, CLI and MCP) adds the optional field `mode` with the value `"overlay"` for whole-file overlay runs. The field is absent for switch runs and in earlier reports.
  - `timings` adds the integer field `overlay_ms` (`0` when no overlay pass runs; readers default earlier reports to `0`).
  - An authored edit without a switch host that changes runtime code now runs in the overlay pass and receives a run status instead of `does_not_apply` with `not-switchable`, moving `authored.counts` accordingly. `not-switchable` stays for `--kill-matrix-for` runs and earlier reports. `--typecheck` checks whole-file overlay edits and reports type errors as `does_not_apply` with `reason: "type-error"`.
  - The scored sections (`summary`, `functions`, `mutants`, `completion`, `gate_outcomes`), exit codes, flags, config keys, runner protocol, and `results.json` format version do not change.
- **Authored mutant `no-runtime-change` reason** ([#6084](https://github.com/fallow-rs/fallow/issues/6084)): `AuthoredNotAppliedReason` in `fallow mutation --mutants --format json` adds the value `no-runtime-change`. An authored edit that has no switch host and changes only comments or erasable TypeScript syntax now reports `does_not_apply` with `reason: "no-runtime-change"` instead of `not-switchable`. The `mutation` `schema_version` stays `"2"`. Consumers that match `authored.mutants[].reason` exhaustively must accept `no-runtime-change`.
- **Security candidate imported callee** ([#6097](https://github.com/fallow-rs/fallow/issues/6097)): `candidate.sink` of `fallow security --format json` may carry an additive optional `imported_callee`. A catalogue row that matches an import under a local alias sets it to the exported name, for example `redirect` for `import { redirect as go } from "react-router"`. `callee` keeps the local name. The evidence of such a candidate names the exported function and the alias: `React Router redirect() (imported as go)`. Without an alias the field is absent and the wire shape does not change, so no `schema_version` moves.
- **Audit brief public API removals** (2026-12-09): the `audit-brief` envelope adds two optional fields. `fallow audit --brief --format json`, `fallow review --format json`, and the brief digest of the review walkthrough guide share this envelope. `deltas.public_api_removed` lists `{ export, consumers }` entries for removed exports in the `public_api_added` scope, and the output omits it when empty. Each `export` uses the `<rel_path>::<name>` key form of `public_api_added`; a renamed entry carries its head path. Each `consumers` array lists sorted root-relative files from other workspace packages that import the export name from the entry module. `graph_facts.exports_removed` counts removed exports, and the output omits it when zero. `graph_facts.api_width_delta` keeps its type and now equals `exports_added - exports_removed`, so it can be negative (before, it always equaled `exports_added`). The decision surface (`decisions`) adds one `public-api-contract` decision per change with a `signal_key` prefix of `removed:`. The typed decision-surface API (`run_decision_surface`) raises the same decision. The decision counts only the consumers outside the diff. The evidence is advisory and changes no audit verdict or exit code. The new fields are additive optional, so no `schema_version` moves. The audit base snapshot cache moves from version 27 to version 28 to store base consumers, and Fallow does not reuse older cached snapshots.
- **Audit brief public API signature changes** (2026-12-09): the `audit-brief` envelope adds two optional fields: `deltas.public_api_changed` and `deltas.public_api_signature_coverage`. `fallow audit --brief --format json`, `fallow review --format json`, and the brief digest of the review walkthrough guide share this envelope. Only a type-aware run reports them. Fallow compares signatures for each published entry point that exists on both sides. `deltas.public_api_changed` lists the changed exports of all compared entry points, as sorted `<declaration path>::<exported name>` keys. The key of an export in the type namespace ends in `:type`, for example `src/a.ts::Handler:type`. The output omits `public_api_changed` when it is empty. `deltas.public_api_signature_coverage` is present when at least one published entry point exists on both sides. It holds `entry_points_compared` (always present, sorted) and the optional arrays `entry_points_skipped` and `entry_points_out_of_scope` (omitted when empty). Each item of `entry_points_skipped` has `entry_point`, optional `base` and `head` reasons, and optional `project` (the first non-ready owner project, head before base). A reason is a gap reason code of the type-aware protocol or one of `declaration-file`, `wildcard-subpath`, `evidence-limit` and `signatures-unavailable`. Treat the reason set as OPEN, as for `baseline_staleness.saved_by`: a later release can add a token, so a reader must accept an unknown string. A `bin`-only JavaScript file outside every TypeScript project goes to `entry_points_out_of_scope`. An inherited base where an entry point is not complete skips that entry point. Added and removed exports stay in `public_api_added` and `public_api_removed`. The evidence is advisory and changes no audit verdict or exit code. Both fields are additive optional, so no `schema_version` moves. The audit base snapshot cache moves to version 32 for per-entry-point signature evidence. Fallow does not reuse older cached snapshots.
- **Audit brief internal export contract deltas** (2026-12-22): the `audit-brief` envelope adds an optional `deltas.contract_deltas` object across changed TypeScript, JavaScript, Vue, Svelte, and Astro files (including under `--gate all`). It holds four arrays: `changed`, `added`, `removed`, and `incomplete`. Each `changed` item has `file`, `export_name`, `line`, `old_signature`, `new_signature`, `consumer_count`, uncapped `consumers` (sorted non-diff consumer paths resolved through barrel re-exports), and optional `consumers_in_diff` (sorted in-diff consumer paths, omitted when empty). Added, removed, and incomplete items also carry optional `consumers_in_diff` when in-diff files consume them. Body-only, comment-only, and formatting-only edits produce zero changed contracts. Incomplete is the default for unprovable syntactic cases (`inferred_return_type`, `inferred_type`, `referenced_type_changed`, `unsupported_syntax`, `parse_error`), reported in `incomplete` with `reason` and optional `detail`. With `--diff-stdin` or `--diff-file`, `deltas.contract_deltas` scopes compared files and consumer partitioning to the supplied diff. The field is additive optional and advisory, so `schema_version` and `decision-surface` do not change.
- **Type-aware blocking diagnostic samples** ([#6368](https://github.com/fallow-rs/fallow/issues/6368)): each entry in `_meta.type_aware.projects[]` and `_meta.check.type_aware.projects[]` may carry an optional `blocking_diagnostics` array. CLI JSON, MCP, and SARIF `properties.typeAware` share this field. The array holds up to 5 entries when structural TypeScript diagnostics block the project. Each entry has `kind` (`config`, `program`, `syntactic`, or `bind`), optional `file`, optional 1-based `line`, numeric `code`, and single-line `message`. Healthy project objects omit `blocking_diagnostics`, so their wire shape stays unchanged and `schema_version` does not move.
- **Type-aware unresolved types** ([#7364](https://github.com/fallow-rs/fallow/issues/7364)): all changes are additive, and the defaults keep each status and exit code. `complete` keeps its meaning, see [What `complete` means](type-aware-analysis.md#what-complete-means).
  - Each entry in `_meta.type_aware.projects[]` may carry an optional `unresolved_requests` object (`count`, `causes`, `samples`). Each entry in `_meta.type_aware.queries[]` may carry an optional `input_gaps` array of `{ kind, count }` items. The output omits both when they are empty. A new `kind` or cause can come in a minor release, so a consumer must accept an unknown value.
  - The new config key `typeAware.unresolvedTypes` (`warn` or `incomplete`, default `warn`) decides if an `input_gaps` entry from unresolved module requests changes the status of a query. Under `incomplete`, each affected query gets the reason `unresolved-types`. In a project with resolved imports, an error-typed member access matching a candidate class member also gets `status: "partial"` with reason `unresolved-types` under both `warn` and `incomplete`, so `--type-aware-require complete` fails instead of claiming `confirmed-no-static-references` ([#8268](https://github.com/fallow-rs/fallow/issues/8268)). No wire field or `schema_version` moves.
  - With `require: "complete"` and `warn`, `gate_outcomes` may carry the `type-aware-unresolved-types` entry. It has `status: "warn"` and `enforced: false`, so it never changes the exit code.
- **Audit decision surface for changed public signatures** ([#6136](https://github.com/fallow-rs/fallow/issues/6136)): the decision surface adds one `public-api-contract` decision per change with a `signal_key` prefix of `changed:`. The `decisions` of the `audit-brief` envelope and the `fallow audit --decisions` envelope carry it. Only a type-aware run with a non-empty `deltas.public_api_changed` raises it. The `signal_key` joins the sorted `changed:` keys with `|`. `anchor_file` and `anchor_line` name the declaration of the first changed export, as the type checker reports it. A re-exported alias anchors to the original declaration. `internal_consumer_count` counts the in-repo modules outside the diff that import that file. The typed decision-surface API (`run_decision_surface`) and the MCP `decision_surface` tool compare no signatures and raise no such decision. `fallow audit --decisions` now resolves `--type-aware`, `--no-type-aware`, `--type-aware-project`, `--type-aware-require` and `audit.typeAware` as `fallow audit` does. Before, it read only `typeAware.enabled` and rejected `--type-aware-project`. With `--type-aware-require`, the command now exits with the gate failure code when the type-aware analysis is less complete than required, as `fallow audit --brief` does. Before, it always exited 0. The decision is advisory and changes no exit code. No `schema_version` moves.
- **Search visibility fields**: the trace envelope of `fallow dead-code --trace FILE:NAME --format json` may carry four additive optional fields on each `direct_references[]` entry, on each entry under `direct_references_by_namespace[].references[]`, and, for a class member trace, on each `owner_direct_references[]` entry: `line` (1-based line of the import statement), `search_visibility` (`found`, `renamed`, or `missed`), `reason` (`import-alias`, `default-import`, `re-export-alias`, `namespace-use`, `dynamic-import`, or `pass-through`), and `search_as` (the name to search for instead). On `owner_direct_references[]` the check uses the owner export name, not the member name. The `--impact-closure` envelope may carry `search_visibility`, `reason`, and `search_as` on each `coordination_gap[]` entry; the worst level over the consumed symbols wins. Such an entry may also carry `search_symbol`, the entry of `consumed_symbols` that these fields describe (`default` for a default export). It is present when `search_visibility` is present. The MCP `trace_export` and `impact_closure` tools return the same CLI payloads. The fields are absent when no check applies (for example, when the consumer source cannot be read), and `search_as` is absent for `found`. A `found` entry carries `reason` only as `pass-through`: the consumer only forwards the export, so a change of the export needs no edit there. Such a consumer is a barrel (`export * from`, `export { name } from`) with no import of the export, or a file that imports the export and has no other use of the binding than a top-level `export { .. }`, `export default` or `export =` of it (`export { name }`, `export { name as other }`, `export default name`, `export = name`). A file that also uses the binding in another place stays a consumer. Such a forwarding file never counts as a gap. The `audit-brief` envelope shared by `fallow audit --brief --format json` and `fallow review --format json`, and the brief digest embedded in the review walkthrough guide, may carry an additive optional `impact_closure.search_gap` object with `total` and `exports[]` (`file`, `export_name`, `line`, `total`, and at most 10 `consumers[]` with `consumer_file`, `line`, `search_visibility`, `reason`, `search_as`). `total` sums the per-export totals, so a consumer of two changed exports counts twice. It is absent when no export whose declaration the diff changes has a `missed` or `renamed` consumer outside the diff. For a `.vue`, `.svelte`, `.astro`, or `.mdx` file, the declaration range comes from the script block, the frontmatter, or the MDX statements. All fields are additive optional under the rule above, so no `schema_version` moves.
- **Audit complexity attribution** (#3277): under `gate: new-only`, a complexity finding matches its base finding by path and function name. The exceeded category is not part of the match. The finding is introduced when no base finding matches it, or when a metric that it exceeds has a higher value than in the base finding. An unchanged or decreased metric keeps the finding inherited, also when the exceeded category changes. Each same-named finding counts once in `complexity_introduced` and `complexity_inherited`. The JSON fields do not change, so `schema_version` does not change. The audit base snapshot cache moves to version 11, so older cached snapshots are not reused.
- **Audit worsened complexity findings** (2026-10-19): under `gate: new-only`, a matched complexity finding that is not introduced is `worsened` when a measured value is higher than in its base finding. The measured values are cyclomatic, cognitive, CRAP (only when both sides have a score) and the line count. The line count must grow by at least 5 lines. Each complexity finding of `fallow audit --format json`, the MCP `audit` tool and the programmatic audit carries two additive optional fields:
  - `attribution`: `introduced`, `worsened` or `inherited`.
  - `worsened_metrics`: `metric`, `base` and `head` for each grown value.

  The `attribution` object gains two additive optional fields: `worsened` (the active mode) and `complexity_worsened` (a count). A worsened finding is also counted in `complexity_inherited`. The `introduced` flag keeps its meaning, so the existing fields and `schema_version` do not change. The new `audit.worsened` config key and the `--worsened` flag (`warn`, `error` or `off`, default `warn`) decide the effect on the verdict:
  - `warn`: a worsened finding makes the verdict at least `warn`, and the exit code stays 0. CI that passed before does not fail after the upgrade. A `pass` verdict can become `warn`, and a GitHub check run then reports `neutral` instead of `success`.
  - `error`: a worsened finding counts like an introduced finding.
  - `off`: no finding is worsened. The verdict and the check run stay as before the upgrade.

  A finding whose exceeded metric grew stayed introduced in both modes, as since #3277, until the entry "Audit growth of an exceeded complexity metric" changed it. SARIF results put `attribution` and `worsened_metrics` in the property bag. CodeClimate descriptions name the grown values. Fingerprints do not change. The GitHub Action adds the `worsened` input, and the GitLab template adds `FALLOW_AUDIT_WORSENED`. The audit base snapshot cache moves to version 14, because each complexity entry now holds its line count.
- **Audit growth of an exceeded complexity metric**: under `gate: new-only`, a matched complexity finding whose exceeded metric grew is now `worsened`, not `introduced`, when it stays in the same severity tier (`moderate`, `high` or `critical`). It stays `introduced` when the growth moves it to a higher tier, and when it exceeds a metric that the base finding did not exceed and that metric grew. The exceeded flags and the tier of the base finding come from the base run. With the default `audit.worsened: warn`, such a run moves from verdict `fail` and exit code 1 to verdict `warn` and exit code 0. `audit.worsened: error` keeps the earlier gate for this growth. With `audit.worsened: off`, growth of an exceeded metric stays `worsened` and gives verdict `warn`; growth only in metrics that the finding does not exceed stays `inherited`, as before. The JSON fields do not change, so `schema_version` does not move. The audit base snapshot cache moves to version 15, because each complexity entry now holds the exceeded flags, the severity tier and the coverage source of the base finding.
- **Audit estimated CRAP under the new-only gate**: under `gate: new-only`, a complexity finding that exceeds only the CRAP threshold, with `coverage_source` `estimated` or `estimated_component_inherited`, has `effective_severity: warn`. It stays in the report, and it makes the verdict at least `warn`, not `fail`. SARIF reports it at level `warning`. A finding that also exceeds cyclomatic or cognitive complexity, and a CRAP score from measured coverage (`--coverage`, `health.coverage`, `FALLOW_COVERAGE` or runtime coverage), keep the gate. A CRAP score from estimated coverage no longer makes a matched finding introduced. A CRAP score that the base finding does not have is not growth. Such a finding is now `worsened` or `inherited`. The exit code of such a run can move from 1 to 0. `gate: all` does not change. The JSON fields and the base snapshot cache format do not change, so `schema_version` does not move.
- **Audit complexity findings in test files**: under both audit gates, a complexity finding in a test file has `effective_severity: warn` and the new optional field `gate_exemption: "test-file"`. The shared test-path rule decides what a test file is (specs, test directories, end-to-end suites, mocks and fixtures). The finding stays in the report with its attribution, and it makes the verdict at least `warn`, not `fail`. The exit code of such a run can move from 1 to 0. SARIF reports it at level `warning` and puts `gate_exemption` in the property bag. `fallow health` does not change. The new field is additive, so `schema_version` does not move. The base snapshot cache format does not change.
- **Audit attribution of a class that the base could not check**: under `gate: new-only`, a dead-code class that the base run does not report because it cannot prove it (today `unused_catalog_entries` while a workspace pattern directory is missing in the base checkout, for example a gitignored clone) is inherited in the head. Such findings move from `introduced` to `inherited`, and the exit code of such a run can move from 1 to 0. The JSON fields do not change, so `schema_version` does not change. The audit base snapshot cache moves to version 16, so older cached snapshots are not reused.
- **Audit findings outside the changed files**: under `gate: new-only`, `fallow audit`, the MCP `audit` tool and the programmatic `run_audit` report every dead-code finding that the base snapshot does not report, in any file. Before, only unused files and unused exports had this rule. A change that removes the last use of a dependency, a type, an enum member or a class member now reports that finding, also when the manifest or the declaring file did not change. The same rule applies with `--diff-file`, `--diff-stdin` and `FALLOW_DIFF_FILE`. Such a finding has `introduced: true` and counts in `attribution.dead_code_introduced`, so a run that passed before can now exit 1. A finding outside the changed files that the base also reports stays out of the report. A path argument and `--workspace` still limit the report, but an edit outside the path can now introduce a finding inside it. An introduced duplicate export names all its files, not only the changed ones. A config change that removes an entry point also introduces the unused types, members and dependencies that it causes. A config change that only turns a rule on introduces nothing. `gate: all` keeps the report to the changed files. The JSON fields do not change, so `schema_version` does not move. The audit base snapshot cache moves to version 4015, so older cached snapshots are not reused.
- **Audit unused code outside the changed files**: under `gate: new-only`, `fallow audit`, the MCP `audit` tool and the programmatic `run_audit` also report an unused file or unused export outside the changed files when the base snapshot does not report it. The change removed the last use of that code, or a change to the config file of the run (for example a removed entry point) made it unreachable. Such a finding has `introduced: true` and counts in `attribution.dead_code_introduced`, so a run that passed before can now exit 1. An unused file or unused export outside the changed files that the base also reports stays out of the report. `gate: all` keeps the report to the changed files. The JSON fields do not change, so `schema_version` does not move. The audit base snapshot cache moves to version 22, so older cached snapshots are not reused.
- **Audit attribution after a merge of the default branch**: under `gate: new-only` with an auto-detected base, audit also takes base snapshots at the merged default-branch commits: `MERGE_HEAD` of a merge in progress when the remote default branch contains it, and the merge-base of the default branch and `HEAD` when the base does not contain it. A dead-code, styling, duplication, cycle, boundary or public-API key that one of these snapshots has is inherited. A complexity finding is introduced only when it is introduced against every snapshot. Findings that a merge brought in from the default branch therefore move from `introduced` to `inherited`, and the exit code of such a run can move from 1 to 0. A semantic dead-code snapshot with another type-aware identity adds no refined keys, and a snapshot that fails is left out. The changed files and the diff-risk rules still use the primary base. An explicit `--base` or `FALLOW_AUDIT_BASE` keeps the single-base comparison. The JSON fields and the base snapshot cache format do not change.
- **Audit styling fields**: `fallow audit` includes styling analytics by default. The nested `complexity` block (the health sub-analysis payload) may contain `css_analytics`, `styling_health`, and `styling_findings` for CSS, Sass/Less, CSS Modules, Tailwind/shadcn/CVA, StyleX/PandaCSS, vanilla-extract, styled-components, and Emotion projects. Under `gate: new-only`, styling findings carry the same optional `introduced` marker as other findings and the attribution block includes `styling_introduced` / `styling_inherited` totals. These fields are additive JSON output, and styling findings are verdict-neutral unless the corresponding rule is configured to `error`; they do not require a `schema_version` bump under the additive-field policy. Snapshot-diffing consumers can set `audit.css: false` or pass `--no-css` to suppress styling entirely.
- **Audit brief focus score components**: `focus.review_here[].score.security_taint` and `focus.deprioritized[].score.security_taint` are now omitted from the wire while the component is zero, the same treatment `runtime` already had. It is a permanently zero component today (no security pass is threaded onto the brief path), and publishing it as a required field made it read as a measurement that found nothing rather than as something nothing measured. It reappears with a non-zero value if and when a security pass feeds the brief. A consumer that sums the components must read an ABSENT component as zero; `total` is unchanged and still equals the sum of every component that ran. This REMOVES a wire field on every run rather than adding an optional one, so it is not covered by the additive-field exemption: the `audit-brief` envelope shared by `fallow audit --brief --format json` and `fallow review --format json`, and the brief digest embedded in the review walkthrough guide, bump `schema_version` from 9 to 10. Schema 9 already introduced the impact-closure count and sample changes documented below. Consumers pinning the exact key set of `score` should widen it to treat both `security_taint` and `runtime` as optional.
- **Audit brief focus evidence components** (2026-11-11): the `score` object of each `focus.review_here[]` and `focus.deprioritized[]` unit of the `audit-brief` envelope (`fallow audit --brief --format json`, `fallow review --format json`, and the brief digest of the review walkthrough guide) may carry four additive optional integer components: `churn` (the recency-weighted commit count of the file in the churn pass of the brief, in capped bands; absent for a test file), `worsened` (the changed functions whose complexity grew against the base), `test_reach` (the changed exports that no test runs for real: `mocked-only`, `none`, or `none-file` in a project with tests) and `mutation` (the surviving mutants on added lines, from the new `fallow audit --mutation-report <file>` flag). Each component is absent while it is zero. Without `--mutation-report`, `mutation` is not measured; its absence does not mean that no mutant survives. `total` stays the sum of every component, so these components can move a unit from `not-prioritized` to `review-here` and change the rank order. The `reason` text gains one clause for each present component, after the earlier clauses. `triage.risk_class` and `triage.review_effort` do not read the focus score and do not change. A run without a git history has no diff and no base, so without `--mutation-report` it gives the same JSON as before. A run with a git history can get `churn` and `test_reach` without any new flag. Additive optional under the rule above, so no `schema_version` moves. Consumers that sum the components must read an absent component as zero.
- **Audit brief ownership section** (2026-09-24): the `audit-brief` envelope shared by `fallow audit --brief --format json` and `fallow review --format json`, and the brief digest embedded in the review walkthrough guide, may carry an additive optional `ownership` object ([#2599](https://github.com/fallow-rs/fallow/issues/2599)). Fallow computes it from the CODEOWNERS file alone and reads no git history. It holds `group_count`, `transitive_only_count`, `unowned_direct_count`, a capped `groups` rollup of `{ owner, direct_count, affected_count }` with `groups_omitted`, and an optional `slices` array. `slices` is present only when `partition.independent_slices` is present, aligned by index, and each entry is `{ module_dirs, owners, separable }`. Each file maps to its primary owner, and a file that no rule owns belongs to the `(unowned)` group. `groups[].direct_count` counts all changed files, also files that are not source files, while slice owners come only from the source files of the partition units. The key is absent when no CODEOWNERS file is found or the file cannot be read. A configured `codeowners` path that fails prints a warning on stderr. The field is additive, so the general policy does not require a version bump. The brief `schema_version` moves from 10 to 11 as a deliberate additive bump for capability detection: without it, a consumer cannot tell "no CODEOWNERS file" from "an older fallow" when the key is absent. Consumers that need the section should require `schema_version >= 11`.
- **Audit and combined workspace diagnostics**: three envelopes report more in `workspace_diagnostics[]`, and a shared dedupe fix widens the list and programmatic envelopes on one project shape (issue #2366). `fallow audit --format json` and the `audit-brief` envelope shared by `fallow review --format json` and `fallow audit --brief --format json` carried the config-load workspace-discovery kinds and the source-discovery kinds under `dead_code.workspace_diagnostics[]`, and now additionally carry the two analysis-stage kinds (`malformed-pnpm-workspace-yaml`, `bun-lockb-override-resolution-skipped`) and `undeclared-workspace`, which the analyze pipeline appends after the config-load stash; a consumer pinning the exact set of kinds those two envelopes can emit should widen it by three, not two. The bare combined `fallow --format json` gained a NEW top-level `workspace_diagnostics[]`, an optional field absent when the run records no diagnostics, which is additive under the rule above; only there was the array previously always absent. The two audit-family paths are the same `CheckOutput` array the standalone `dead-code` envelope already documents. All three use root-relative paths, are deduplicated on the whole `kind` (payload included) plus `path` so two overlapping workspace globs still report the same directory once per pattern, and are omitted when empty; none bumps `schema_version`. The combined envelope's `check`, `duplication`, and `health` sections never carry the array. That payload-aware dedupe is shared, so two further surfaces report one entry more on a project where two workspace globs match the same package-less directory: bare `fallow project info --format json`, and every envelope built from an engine session's diagnostics snapshot (the MCP `project_info`, `find_duplication`, and `check_health` tools plus the programmatic dead-code and combined routes). Those previously collapsed the two `glob-matched-no-package-json` entries into one and now agree with `fallow project workspaces --format json`, which always reported both. Three consequences of the payload deciding identity: the recorded `pattern` drops a no-op `./` prefix (`"./apps/**"` is reported as `apps/**`, in the JSON field and in the warning text; a glob spelled exactly `"./"`, the project root itself, keeps its spelling); the recorded `path` drops the matching no-op `.` component, so one directory has one spelling on every envelope instead of `./pkgs/aaa` on the analysis envelopes next to `pkgs/aaa` on the workspace listing; and workspace discovery deduplicates before it returns, not only the process registry. Because `package.json` `workspaces`, `pnpm-workspace.yaml` `packages`, `deno.json` `workspace`, and the root `tsconfig.json` references are additive sources, a repository declaring one glob in two of them (the conventional pnpm layout) reported every package-less directory under it once per spelling and now reports it once, on `fallow dead-code`, `check`, `duplication`, `health`, `list --workspaces`, and `workspaces --format json`, through the MCP `project_info` tool, and under `dead_code` in `fallow audit` and `fallow review --format json`; the aggregated stderr warning, built from the same list, likewise names the true directory count with each example once, as do the `N workspace discovery diagnostics` summary line every human-format command prints and the per-entry block `fallow project workspaces` and `fallow project workspaces` print. SARIF, markdown, compact, badge, CodeClimate, and the cache format carry no workspace diagnostic and are unchanged. The two shapes are independent: the `./` normalisation alone changes the recorded `pattern`, `path`, and `message` on a repository that declares each glob once through one source, so a consumer pinning snapshots should expect movement whenever a manifest spells a workspace glob with a leading `./`, whether or not that glob is declared twice. The same fold covers a second shape on the same surfaces: a malformed workspace member reached through both an npm glob and a root `tsconfig.json` `references[]` entry reported one `malformed-package-json` diagnostic per source and now reports one in total. Two overlapping globs declared in one manifest still report the same directory once per `pattern`. No kind is new on any of these envelopes and no field changes type, so no `schema_version` moves; a consumer counting entries per directory should expect one per distinct matching pattern.
- **An excluded nested workspace is out of scope**: with `--workspace <parent> --workspace '!<nested>'`, where `<nested>` is a workspace below `<parent>`, the commands `dead-code`, `check`, `duplication`, `health`, `security`, `flags`, `suppressions`, `audit` and the programmatic routes no longer report the files of `<nested>`. Before, the exclusion had no effect below a selected root. A saved baseline of such a run can hold entries of the excluded workspace; they are now stale. A file in a nested workspace that no `workspaces.settings` key selects now uses the global `ignoreDependencies` and `includeEntryExports` values, not those of its parent workspace. No field changes and no `schema_version` moves.
- **`hotspot_summary` carries the clock its numbers were measured against**: `hotspot_summary.clock` is an additive optional object on the `health` envelope (and on the health block the audit and combined envelopes embed) with three required members: `source` (`environment`, `head_commit`, or `wall_clock`), `epoch_secs` (the reference instant in unix seconds), and `reproducible` (false only for `wall_clock`). Churn recency weighting, hotspot ranking, and ownership `stale_days` are all measured against one instant, and whether that instant is reproducible decides whether two runs over the same commit can be compared. The human report already said so in a stderr warning, which `--quiet` removes and a machine consumer never sees; the JSON consumer who most needs the answer was the one who could not get it. `head_commit` and `environment` (set via `FALLOW_CLOCK_EPOCH`) both resolve identically on every run over one commit; `wall_clock` is the fallback when no commit timestamp is readable, which is what imported churn (`--churn-file`) on a non-git tree hits. Pass `epoch_secs` back as `FALLOW_CLOCK_EPOCH` to reproduce a run's churn-derived numbers. The object is present whenever `hotspot_summary` is, and `hotspot_summary` is emitted whenever the run measured churn, which a default `fallow health --format json` over a git repository does; `--hotspots` adds the per-file `hotspots[]` listing beside it rather than gating the summary. So a health run over a git repository gains the `clock` key, and only a run with no readable git history (where `hotspot_summary` is absent entirely) stays byte-identical. No `schema_version` moves: nothing existing is renamed, removed, or retyped, no value joins an enum-valued required field, and no required field is added to a documented finding, which are the four conditions that bump. Treat the `source` value set as closed; it is the three resolution paths the clock has.
- **A dead-code baseline is judged against the scope it records**: on `dead-code`, `check`, bare `fallow` and `architecture`, `baseline_staleness.change_scoped` and `scope_reasons` now say that this run cannot judge the loaded file. They no longer say only that the run was narrowed. `production` and `include-entry-exports` appear when the run and the file differ on that channel, so `production` can appear on a run without `--production`. `rule-filter` appears when the file holds a category that the run does not report. The field shapes do not change, and the schema version does not change. `duplication` and `health` keep the old meaning. These exit codes change for a job that armed `--fail-on-stale-baseline`: a same-mode production or `includeEntryExports` run, and a filter-only run that covers the file, can exit 1 where it exited 0 when the file holds a stale entry; a run in another mode than the file exits 0 where it exited 1, with the status `skipped`. The stale advisory can also appear on those same-mode runs without the gate. `fallow config baselines prune` accepts `--production` and honors `--include-entry-exports`. It refuses a file saved in another mode with `reason_code: "scope-mismatch"`, exit 2, and an action that holds the command to run. A file with no record of a mode that the run uses is refused too, so `prune --check` can go to exit 2 for a config-production user with an older file. Health and duplication baselines gain an additive optional `scope_reasons` array, written only for a production save and read only by the prune guard. An older `fallow config baselines prune` refuses such a file with `unknown-fields`, because a rewrite would drop the field.
- **`baselines prune` and type-aware dead-code baselines** (issue #6345): `fallow config baselines prune` now reads `--type-aware`, `--no-type-aware` and `--type-aware-require`. Before, it accepted these flags and ignored them. It also accepts `--type-aware-project`, which it rejected before. For a dead-code file that records `rule-filter`, prune runs the dead-code analysis with the rule filters that the non-empty categories of the file name. The filters select the same opt-in rules and the same type-aware capabilities as the save. Prune can therefore judge a filtered type-aware save where it reported `incompatible-identity` before. It also keeps the entries of an opt-in rule that only the save filter turned on, where it removed them before. `prune --check` can exit 0 or 1 where it exited 2, and 0 where it exited 1. When the run and a dead-code file differ in the type-aware mode, the action is a `prune-baselines` action with `--type-aware` or `--no-type-aware`, not a `resave-baseline` action. A printed command keeps `--type-aware` and `--type-aware-project` when the run was type-aware. With `--type-aware-require complete`, a type-aware analysis that is not complete makes the dead-code file an `error` with exit 2. The field shapes do not change.
- **Baseline staleness reaches machine consumers** (v3 record): v4 has the object in other places, and it has no `unrecognised_format`, no `saved_by` and no Action output `baseline-unrecognised`. See [Baseline files in v4](#baseline-files-in-v4-2026-12-23). In v3, `baseline_staleness` is an additive optional object carried at the `dead-code` / `check` envelope root (including the `dead-code-grouped` envelope), at the `duplication` envelope root (grouped and ungrouped, CLI and programmatic lineages), and inside `summary` on `health` (grouped and ungrouped), where it replaces the object of the same name that shipped in 3.12.0 and keeps every member it had. It is emitted whenever a `--baseline` was loaded and absent otherwise, so a run without a baseline is byte-identical. `fix` and `security` accept no baseline staleness and carry no object. Members: `baseline_entries`, `matched_entries`, `stale_entries`, `current_findings`, `change_scoped`, `stale`, `warning` (`none` / `zero-overlap` / `partial`), `gate_trips`, and `moved_entries`, which only `health` can ever set above zero: `dead-code` and `duplication` match entries by fingerprint and never classify one as moved, so they report `0`. `moved_entries` stays a required member on every carrier, so health's published shape is unchanged and no field is retyped. Until now the staleness verdict lived on stderr only, which `--quiet` removes, so the documented CI paths (the GitHub Action, the GitLab template, and every MCP tool) could not see it at all. Read `change_scoped` before dividing `matched_entries` by `baseline_entries`: a run narrowed to part of the project compares a whole-project baseline against a slice and can report `matched_entries: 0` on a perfectly healthy baseline, which is why both `stale` and `gate_trips` are false there. A narrowed run also carries `scope_reasons`, an additive optional ARRAY of kebab-case channel names present and non-empty exactly when `change_scoped` is true, absent otherwise, so a whole-project run stays byte-identical. Both members come from one predicate per command, so the boolean and the array cannot disagree. The names emitted today are `diff`, `changed-since`, `changed-files`, `workspace`, `changed-workspaces`, `scope`, `file`, `rule-filter` and `production`, serialized in that order so two identical runs produce identical bytes. Treat the name set as OPEN, the way `gate_outcomes` keys are open. Which names a command can emit differs per command and a consumer must not assume otherwise: `dead-code` reads the flags and can name every channel, while `duplication` and `health` see an already resolved changed-file set and report `changed-files`, and `health` reports `workspace` for both `--workspace` and `--changed-workspaces` because at that point it cannot tell them apart. `duplication` emits only `changed-files` and `production`, because its comparison runs before the report-narrowing filters and a `--workspace` or positional-path run still compares the whole project. Read the array to tell narrowing you can remove from narrowing you chose; `production`, `workspace` and `changed-workspaces` are the caller's own decision about what to analyze, and the GitHub Action and the GitLab template now use exactly that rule instead of guessing from their own inputs, which also makes scoping passed through `args` or `FALLOW_ARGS` visible to them. The Action publishes it as the new `baseline-scope-reasons` output, empty when the run was not narrowed or the binary predates the member. A run that loaded a non-empty baseline and was narrowed ONLY by channels a repeat can drop (`diff`, `changed-since`, `changed-files`, `scope`, `file`, `rule-filter`) also gains a `next_steps[]` entry with `id: "recheck-baseline"`, whose command re-reads that baseline over the whole project. One exception: the entry is withheld while `FALLOW_DIFF_FILE` is exported and the run was diff-scoped, because the command drops a flag and not the environment, so it would narrow again and offer itself again. Like every other entry it is runnable as-is and never mutating, so it re-reads and reports rather than re-saving. A run narrowed by `production`, `workspace` or `changed-workspaces` carries no such entry: the entry's command carries `--baseline` and nothing else, and those three channels resolve from the project config and the environment as well as from a flag, so the suggested command would come back just as narrow and re-emit the entry without end. That is the same removable-or-not split the two CI integrations apply, so a consumer reading `scope_reasons` and a consumer following `next_steps` reach the same conclusion. It is emitted on a zero-finding run too, which is exactly the run where a rotted baseline is otherwise silent, and it participates in the existing three-entry cap. `stale` and `gate_trips` answer different questions and legitimately disagree: `stale` mirrors the unasked-for stderr advisory, which stays silent below a quarter of the baseline and on a run that produced no findings at all, while `gate_trips` mirrors the opt-in `--fail-on-stale-baseline` rule, which fires on any unmatched entry AND on a baseline the reading command could not read as its own (`unrecognised_format: true`), because such a file protects nothing at all. Those two halves differ in one way: the unmatched-entry half stands down on a narrowed run, because a slice of the project cannot judge a whole-project baseline, and the recognition half does not, because which command wrote a file does not depend on how much of the project was analyzed. `gate_outcomes["stale-baseline"].status` still equals `gate_trips` on every single-analysis command, which is the identity that object exists for; `fallow audit` is the documented exception below, where the entry stands down for every baseline by design. A rotted baseline on a cleaned project therefore reports `stale: false` with `gate_trips: true`; that is the contract, not a defect, and `current_findings` is published so the divergence is explainable from the envelope alone. `gate_trips` describes the baseline, not the run's exit code: `health --report-only` is an explicit request never to fail, so such a run exits 0 and says so on stderr while still reporting `gate_trips: true`. The object is emitted with or without the flag. SUPERSEDED in part by the `gate_outcomes` bullet below: the flag also moves `gate_outcomes["stale-baseline"].enforced`, because whether a verdict is armed is part of the verdict. `baseline_staleness` itself, `gate_trips` included, is still identical with and without the flag. Dead-code's older `baseline` object (`entries`, `matched`) is untouched and keeps its meaning; new consumers should read `baseline_staleness`, whose `baseline_entries` and `matched_entries` always agree with it. `fallow audit` now publishes one object per baseline it loaded: at the root of its `dead_code` section (where the standalone `dead-code` envelope carries it, so a consumer's path is `<section>.baseline_staleness` on both), at the root of its `duplication` section, and inside its `complexity` section's own `summary`. Each is additive and optional, absent when that baseline was not loaded, and no `AUDIT_SCHEMA_VERSION` moves; the `duplication` object is not in the generated schema's `DuplicationReportPayload`, because a typed member there would collide with the `baseline_staleness` that `DuplicationOutput` flattens into the standalone envelope root, and the section validates it as an additional property. All three always report `change_scoped: true`, and `gate_trips: false` unless that section's baseline was one no command could read as its own, because every audit analyzes only the changed slice and the gate is inert on it by design, so nobody should build a gate on them. Their `scope_reasons` differ by sub-pass and are measured, not assumed: `dead_code` reports `changed-since`, because audit resolves its base ref and passes it to that sub-pass as a ref, while `duplication` and `complexity` report `changed-files`, because they receive an already resolved set. An audit that loaded any baseline also carries `gate_outcomes["stale-baseline"]` as `{status: "skipped", enforced: false}`: one entry for up to three baselines, for the same reason the CLI prints its inertness note once. That entry is what puts the fact in the `Gate outcomes:` line the sticky comment and the MR note already render, and in the MCP's gate sentences. Both integrations now emit one log line per audit baseline naming the unscoped command that can judge it (`duplication` points at `fallow duplication` and `complexity` at `fallow health`, because the section label is not the command), and both reject `--fail-on-stale-baseline` on an audit run wherever it was still reachable, which is through the `args` input and `FALLOW_ARGS`; the pair was already rejected through their baseline inputs. `fallow report --from` re-renders a saved envelope and carries the object only if the saved envelope already had it. No `schema_version` moves on any envelope: nothing existing is renamed, removed, or retyped, no value joins an enum-valued required field, and no required field is added to a documented finding, which are the four conditions that bump. The generated TypeScript contract renames the `HealthBaselineStaleness` interface to `BaselineStaleness` now that three commands share it, and ships `export type HealthBaselineStaleness = BaselineStaleness` as a deprecated alias so the old import keeps compiling. A loaded baseline written in another command's format now says so, on CLI stderr, in the Action's step log and job summary, in the GitLab job log, and in the MCP tools' `warnings` array, and carries `unrecognised_format: true` on the wire. That member is an additive optional BOOLEAN on `baseline_staleness`, present only when true, so an envelope from a run that loaded its own baseline is byte-identical to a pre-change one; read it as absent-means-false. Every verdict such a run derives was already green and honest (nothing to judge, so no entry could go unmatched), which meant a repository that pointed `--baseline` at a baseline another command saved gated on it forever without a word. All three commands set the member, on one rule: a saved baseline states which command wrote it in its top-level `kind`, and a file that names another command is not this command's baseline whatever it contains. A file that names none is a baseline saved before that member existed, and there the keys the file carries decide, measured against the keys the reading format writes. `dead-code` used to reject a foreign file with exit 2 instead, because five of its fields carry no serde default, so the same mistake crashed one command and went green on the other two; it now classifies the file before deserializing it, and invalid JSON or a dead-code baseline missing part of itself still exits 2. The dead-code `analysis_identity` rejection never caught this, because that field is itself defaulted and a syntactic run finds no incompatible fields. The decision is never `baseline_entries == 0`: a baseline saved from a project with nothing to record carries zero entries, is legitimately empty, and earns no note anywhere, which is what the documented save-on-a-green-main workflow produces. A consumer that wants the same distinction must read `unrecognised_format` for the same reason. The exit code moves only through `--fail-on-stale-baseline`, which such a file now trips: see the `gate_trips` rule above. A run that armed no gate keeps its exit code. The stderr note prints regardless of `--quiet`, names the command that saved the file when the file says so, because the fact appears in no human report and `--ci` implies `--quiet`. The Action publishes the member as the new `baseline-unrecognised` output, empty when no baseline was loaded, when the baseline belongs to the command that read it, or when the binary predates the member; neither integration gates the line on its own baseline input any more, so a baseline passed through `args` or `FALLOW_ARGS` earns it too, without a path to name. Treat the `warning` value set as closed: it is the three advisory outcomes the engine has.
- **Focused type-aware reports** ([#6672](https://github.com/fallow-rs/fallow/issues/6672)). Export and member traces and exact-symbol impact reports set `type_aware.enabled` to true when they carry semantic evidence. With `--type-aware-require=complete`, the CLI, the programmatic `run_focused_trace` API and the MCP `trace` tool publish `gate_outcomes["type-aware-require"]`. A partial or unavailable proof gives `status: "fail"` and `exit_code: 1`. Report-only mode keeps the proof and verdict with `enforced: false` and `exit_code: 0`. Best-effort queries omit the gate.
- **Every gate a run armed reaches machine consumers**: `gate_outcomes` is an additive optional OBJECT keyed by gate name, carried at the envelope root of `dead-code` / `check` (grouped included), `duplication` (grouped and ungrouped), `health` (grouped and ungrouped), `audit`, `security`, and the bare combined run, where it sits at the root rather than per section, so the `.check.regression` versus `.regression` split stops mattering for the verdict. Combined mode accepts none of the health gate flags (`--min-score`, `--min-severity`), so the health sub-analysis arms nothing there but its default rule and, when the `coverage-gaps` rule is `error`, the `health-coverage-gaps` gate; the combined object carries the default rule of each section that ran (`error-severity-findings` for dead code, `health-findings` for health) and what combined mode can arm, which is `regression`, `stale-baseline`, `baseline-growth`, `type-aware-require`, `type-aware-unresolved-types`, `type-aware-fallback`, `parse-error`, `duplication-threshold` and `duplication-findings`. In v4, every format enforces the same gates. `--fail-on-findings` and `--ci` promote clone warnings to errors. An advisory entry can report `fail` without a failure of the human run: an example is a `stale-baseline` entry that `--fail-on-stale-baseline` did not arm. The CLI always emits the object on every envelope that has a default exit rule, also when no flag armed a gate, and it always contains that default rule: `error-severity-findings` on dead-code, check and combined, `health-findings` on health, `security-advisory` on security (`enforced` only when `--fail-on-findings` or an `error` rule severity lets it fail the run) and `audit-verdict` on audit. A JSON reader therefore sees a failing run without the exit code. `duplication-findings` counts clone groups at error severity after baseline and suppression filters. The threshold is zero. If the rule is off or excluded, the findings gate and any configured percentage gate report `skipped`. The object is never emitted empty. Before this change the object was emitted only when a flag or config ARMED a gate, so an older binary can still exit 1 carrying no object; see the behavior change below. A gate is armed by a flag or by config; the default rule is in the object whether or not anything armed it, so the object always explains the exit code it sits beside. Each entry has two required members, `status` (`pass` / `warn` / `fail` / `skipped`) and `enforced` (whether a `fail` from this gate makes the run exit non-zero), plus optional `observed` and `threshold` numbers where the gate compared one, and an optional `threshold_label` string where `threshold` does not carry its own unit. `observed` and `threshold` are always in the SAME unit, so the two can be compared directly: `regression` publishes the issue-count delta against the allowance that tolerance permits, not the tolerance's own number, and sets `threshold_label` to the tolerance as the user spelled it (`"50%"` or `"5"`) so a percentage survives onto the grouped envelope, which carries no `regression` object to read `tolerance_kind` from. `health-min-severity` sets `threshold_label` to the severity floor, so its count is recoverable from the entry alone. **A gate fails the build when `status` is `fail` AND `enforced` is true.** Neither member decides it alone: `enforced` is true on every armed gate including the ones that passed, so gating on it by itself fails every run that armed anything, and `status: fail` alone fails runs the CLI deliberately let pass. Read `status` on its own to decide what to say, remembering that `warn` and `skipped` are neither a pass nor a failure. With `--report-only`, each gate keeps its verdict and reports `enforced: false`. Every entry is a projection of the rule that already decides the exit code, so `gate_outcomes["regression"].status` and `regression.exceeded`, `gate_outcomes["stale-baseline"].status` and `baseline_staleness.gate_trips`, and `gate_outcomes["security"].status` and `gate.verdict` cannot drift; tests pin each identity. The names emitted today are `error-severity-findings`, `regression`, `stale-baseline`, `baseline-growth`, `duplication-threshold`, `duplication-findings`, `health-min-score`, `health-min-severity`, `health-findings`, `health-coverage-gaps`, `health-runtime-coverage`, `health-unmatched-coverage`, `security`, `security-advisory`, `audit-verdict`, `type-aware-require`, `type-aware-unresolved-types`, `type-aware-fallback`, `parse-error`, `mutation-min-score` (on the `mutation` report, see the entry for `fallow report --mutation-report`), `mutation-regression` (on the `mutation` report, see the entry for `fallow mutation --compare`), `guardrail-weakening` (on `audit`, see the entry for `--fail-on-weakening`) and `stale-threshold-override` (on `health`, see the entry for `--fail-on-stale-threshold-override`). Treat the key set as OPEN, the way `workspace_diagnostics[].kind` is open: a name this build does not recognise means "some gate", not an error, and a gate added later is an additive optional key that bumps nothing. `error-severity-findings` is the CLI's own severity rule and not a count threshold: one finding at `error` fails the run. `--fail-on-findings` promotes warn-tier rules into it, so a project with a rule set to `warn` reports findings and still exits 0. Its `observed` is the number of findings at `error` severity and its `threshold_label` is `error`, as on `health-findings`. `type-aware-fallback` is a note and never fails a run: it is present, with `status: skipped` and `enforced: false`, when the type-aware pass was requested under `best-effort` and no sidecar was found, and the run then reports `unused-export`, `unused-type`, `unused-class-member` and `private-type-leak` findings at `warn`, also under `--fail-on-findings` and `--ci`. `type-aware-unresolved-types` is also a note and never fails a run: it is present, with `status: warn` and `enforced: false`, when the run asked for `--type-aware-require complete` and an unresolved import can affect at least one `complete` query. `observed` is the number of these queries. `security-advisory` reports `skipped` on any run that configured `--gate`, because a configured gate returns before the advisory and a passing gate therefore suppresses it. `health` lists every gate the run evaluated, and `health-findings` is always among them unless `--min-severity` replaces it. Programmatic reports omit the field when no gate ran. `--ci` on its own selects SARIF and carries nothing; `--ci --format json` keeps the explicit format and does carry the object, and `--sarif-file` is the supported way to get both an envelope and a SARIF upload. No `schema_version` moves on any envelope: nothing existing is renamed, removed, or retyped, no value joins an enum-valued required field, and no required field is added to a previously documented finding. **One consequence supersedes a sentence above**: `--fail-on-stale-baseline` now moves exactly one wire member, `gate_outcomes["stale-baseline"].enforced`, because whether a verdict is armed is part of the verdict. The `baseline_staleness` object itself, `gate_trips` included, stays flag-independent, and nothing else in the report moves. The generated TypeScript declares it as `gate_outcomes?: (GateOutcomes | null)`, which admits a `null` the wire never produces: that is how the generator renders every optional object (`baseline_staleness` reads the same way), so guard on presence rather than writing a `null` branch you will never take. `GateOutcomes` is generated as `{ [k: string]: GateOutcome }` with no key union, which is the open key set above; `GateName` is published in the JSON Schema as the catalogue of names this build emits, and it deliberately does not constrain the map. It is referenced by nothing, so the generated TypeScript does not emit it: a TypeScript consumer gets `{ [k: string]: GateOutcome }` and finds the catalogue in the `GateOutcomes` description instead, which the schema emitter builds from `GateName::ALL` and which lists every name. That is the cost of keeping the set open, and it is deliberate. This object is not the `gates` array on the pull-request decision surface (`fallow-pr-decision/v1`), and the two will not converge: that one carries `label`, `observed` and `threshold` as display text for the GitHub check run, this one is a machine verdict with no prose member at all. The display array is now DERIVED from this object for every entry, which is the bullet below; it remains a separate contract with its own members, and a consumer that needs the verdict reads this object rather than parsing display text.
- **Opt-in parse-error gate**: `--fail-on-parse-error` (on `dead-code`, `architecture`, `duplication`, `health`, `audit` and the bare run) and the top-level `failOnParseError` config key arm a new `gate_outcomes["parse-error"]` entry. The entry is `fail` when at least one file has a `source-parse-degraded` or `source-nesting-too-deep` entry in `workspace_diagnostics[]`; other kinds that set `degrades_analysis` do not count. It carries `observed` (the number of such files) and a new optional `files` array on `GateOutcome`, one `{ path, error_count, panicked }` item per file, sorted by path, with the same facts as the diagnostic. An item gains an optional `reason` (`nesting-too-deep`) for a file that is not a parser error; the field is absent otherwise. With `reason` set, `error_count` is `1` and `panicked` is `true` as placeholders, so an older consumer still counts the file. Such a file moved from a `source-parse-degraded` entry to a `source-nesting-too-deep` entry, so a consumer that filters `workspace_diagnostics[]` on the old kind must also match the new one. `files` is absent on every other gate. The gate is never armed by default, so a run that does not opt in keeps its exit code and its envelope byte-identical, and the `source-parse-degraded` diagnostic does not change. A file that `ignoreFindings` covers has no `source-parse-degraded` or `source-nesting-too-deep` entry, so it does not count. An armed gate is enforced in every output format, also on the bare run, because the bare run applies it after the machine renderers; `health --report-only` publishes it with `enforced: false`. `audit` judges every file its sub-passes parsed, not only the changed files, so a file that was already unparseable fails every armed PR audit, also under `--gate new-only`; a per-path exemption for such files is a planned follow-up. The audit `verdict` does not include this gate: an armed audit can report `verdict: "pass"` and still exit 1, and `gate_outcomes` states the exit reason. The stderr gate lines print also under `--quiet` and `--ci`, because SARIF and CodeClimate have no place for the verdict. `fix` rejects the flag with exit 2. The GitHub Action and the GitLab template fail the job on an enforced `parse-error` failure: no input owns the gate, because the entry exists only when the flag or the config key armed it. The health score and `file_scores` do not change. Older binaries reject `failOnParseError` as an unknown config key, so a team that commits the key pins `minimumVersion` to the release that added it. No `schema_version` moves: the gate name joins an open key set and `files` is an additive optional member.
- **Unlisted binaries** (2026-11-04): the dead-code envelope (grouped and ungrouped, CLI and programmatic) gains the `unlisted_binaries` array and the `summary.unlisted_binaries` count. Each entry carries `binary_name`, `used_in[]` (`path`, `line`, `col`, and an optional `script_name` for a `package.json` script), and the standard `finding_id`, `actions`, `introduced` and `effective_severity` fields. The schema keeps the array and the count optional, so a saved envelope from an older version still validates. The array holds a brand-new finding type, so no `schema_version` moves under the additive rule above. The rule `unlisted-binaries` defaults to `warn`, and the config gains the optional `ignoreBinaries` list.
- **Run scope of `fallow mutation tasks`** ([#5289](https://github.com/fallow-rs/fallow/issues/5289)): the `mutation-tasks` envelope may carry an additive optional `scope` object with `kind` (`changed`, `all` or `paths`, the values of the `scope.kind` of the `mutation` report), the optional `base_ref` of a `changed` scope, and `files`, the sorted paths of the files with a mutant result in the report (each status other than `pruned` and `pending`). The list also has a file without a task. A consumer can then tell a mutant that left the open tasks from a mutant that the run did not mutate. The object is absent when the report has no scope, or a scope kind that the version does not know. No `schema_version` moves.
- **Dry-run cache counts of `fallow mutation`** ([#5424](https://github.com/fallow-rs/fallow/issues/5424)): the `cache` object of the `mutation` report adds three integer fields: `dry_run_hits`, `dry_run_misses` and `dry_run_stored`. The `cache` object is absent with `--no-cache`, as before. The fields are not on a finding, so the `mutation` envelope keeps schema version `"2"`. A consumer that validates against a pinned older schema with a closed key set of `cache` must widen it by three keys.
- **Cause of each kept test file of `fallow mutation`** ([#5524](https://github.com/fallow-rs/fallow/issues/5524)): the `cache.reach_selection` object of the `mutation` report adds the optional list `kept_by` and the optional integer `kept_by_omitted`. Each entry has `reason`, `file`, `count`, and the optional `name`, `via`, `rule` and `mutant_id`. The `kept` counts do not change, and the `mutation` `schema_version` stays `"2"`. The values of `rule` are kebab-case and listed in `docs/mutation-testing.md`. A new value can come in a minor release, so a consumer must accept an unknown value.
- **Dry-run facts of a test run for `fallow mutation`** ([#5535](https://github.com/fallow-rs/fallow/issues/5535)): all changes are additive.
- **Source of the reach selection mode of `fallow mutation`** ([#5533](https://github.com/fallow-rs/fallow/issues/5533)): the `cache.reach_selection` object of the `mutation` report adds the required field `source` (`flag`, `config` or `default`). The report has this object only when the mode is not `off`, and each such object now has `source`. No older report has the object with another shape, so `schema_version` stays `2`. A consumer that rejects unknown keys of this object must accept `source`. When Vitest reach selection becomes the default, `cache.reach_selection` is present with `source: "default"` on cached Vitest runs (unless `--no-cache`, kill matrix targets, test-run facts at the same commit, or a known shared-module Vitest config apply). Set `--reach-selection off` or `mutation.reachSelection: "off"` to restore the previous behavior.
  - The new subcommand `fallow mutation test-run [scope flags] -- <command>` runs the test command of the project. Its exit code is the exit code of the command, or `2` when the command does not start. Its name can change before it leaves the experimental scope of `fallow mutation`.
  - The npm package adds the entry `fallow/vitest` with the named export `fallowMutation()`. It gives an empty list unless `FALLOW_MUTATION_TEST_RUN` names a plan file.
  - The `cache` object of the `mutation` report adds the optional object `test_run` (`used`, `fell_back`, `fallback_reasons`, `refused`). The `mutation` `schema_version` stays `"2"`. The reason values are kebab-case and listed in `docs/mutation-testing.md`. A new value can come in a minor release, so a consumer must accept an unknown value.
  - The files `plan.json`, `latest.json` and `facts-*.json` below `<cache dir>/mutation/test-runs/` are internal. Each plan and facts file has a `format` field; a reader refuses another format. The dry-run cache file `dry-runs.json` moves to format version 7, so the first run after the update dry-runs each file again.
- **`fallow report --mutation-report` and the `mutation-min-score` gate** (2026-11-09): all changes are additive.
  - The `mutation` report adds the optional object `gate_outcomes`. It holds one entry, `mutation-min-score`, present only when `--min-score` or `mutation.minScore` sets a minimum and the run is not a `--recheck`. `status` is `fail` when the score in percent is lower than the minimum, `pass` otherwise, and `skipped` (with `observed: null`) when `summary.score` is null. `enforced` is always `true`, and `observed` and `threshold` are in percent. Exit code `1` of `fallow mutation` is exactly an enforced `fail` entry. The `mutation` `schema_version` stays `"2"`. `GateName` adds `mutation-min-score`.
  - `fallow report` adds `--mutation-report <PATH>` and `--mutation-not-run <REASON>` (`event-refused`, `fork-refused`, `no-change-scope`, `interrupted`). The two conflict. They apply to the `pr-comment-github`, `pr-comment-gitlab`, `review-github`, `review-gitlab`, `github-summary`, `github-annotations` and `codeclimate` formats; another format or a saved `fallow fix` envelope exits 2. An input error of the mutation report exits 2 with `FALLOW_MUTATION_REPORT_INVALID`. A report that does not parse gives a warning on stderr and exit 0. Without either flag, every output is byte-identical to the earlier release.
  - With a flag, the render merges `gate_outcomes["mutation-min-score"]` into the analysis envelope, so the gate lines and the decision gate rows name it.
  - The rule registry adds `fallow/mutation-survived` in the new category `Tests` (before `Other` in the category order of the CI tables). `fallow schema` lists it with the command `mutation` and `default_severity: null`. Its CodeClimate issues have the severity `minor`, the category `Bug Risk`, and a fingerprint of the rule, the path, the operator and the mutant id.
  - The PR decision (`fallow-pr-decision/v1`) adds a `mutation` gate row (label `Mutation testing`) after the command row, and a `mutation-min-score` row (label `Mutation score`) from the merged gate. The decision `conclusion` rule does not change.
  - The command-surface row of `mutation` keeps `ReportFrom::Refused` and `CiIntegration::Omitted`. The new reasons point to `report --mutation-report`. `report --from` still refuses a `mutation` report as the primary input.
  - The CI mutation step ships in the same release as this change. The GitHub Action has the outputs `mutation-outcome` (`ok`, `skipped`, `gate-failed`, `tool-failed`, `refused`, `interrupted`), `mutation-completion`, `mutation-score`, `mutation-results` and `mutation-report-rendered`. `fallow-mutation-status.json` holds only `outcome`, `exit_code` and `not_run_reason`.
- **SARIF output of mutation survivors** (2026-12-22, [#6811](https://github.com/fallow-rs/fallow/issues/6811)): all changes are additive.
  - `fallow mutation --format sarif` writes a SARIF 2.1.0 document with one run. Earlier versions exit 2. `--plan` and the subcommands still exit 2 with this format, except `test-run`. `test-run` ignores `--format`, runs the test command and gives its exit code, as before. The exit codes of a run do not change. A run that exits 2, or that a signal stops, writes no SARIF and does not change the `--output-file`.
  - `fallow report --mutation-report <PATH> --format sarif` adds the same run after the analysis runs. Earlier versions exit 2. `--mutation-not-run` is accepted and adds no run. The report of a failed run adds no run and gives a warning on stderr. `--format markdown` still exits 2 with these flags. Without either flag, the SARIF output does not change.
  - The run has the category `fallow/mutation/` and the run properties `staleFiles` and `completion`. Each result has the rule `fallow/mutation-survived`, the level `note`, the properties `mutant_id`, `operator`, `original`, `replacement` and `covering_tests`, and the two location-free fingerprints of the CodeClimate issue. `fallowFinding/v1` is the mutant id.
  - In each `--mutation-report` format, a report with a mutant that has no `status` is now unreadable. Earlier versions left that mutant out without a message. Each Fallow version writes the field.
  - The extension protocol (Wire v1) does not change.
- **GitHub Action standalone `check-run` input and `merge_group` auto-scoping** (2026-12-14): the GitHub Action adds the `check-run` input (`auto`, `true`, `false`; default `auto`) and moves Check Run posting out of `action/scripts/comment.sh` into a dedicated `Post check run` step (`action/scripts/check-run.sh`). `auto` keeps existing behavior: it posts a `Fallow` Check Run when `comment: true` on a `pull_request` event. `true` posts the Check Run independently of `comment` on `pull_request`, `merge_group`, `push`, `schedule`, and `workflow_dispatch` events (excluding `pull_request_target`, `command: fix`, and `command: security`). `false` disables Check Run posting even when `comment: true`. Invalid values fail fast with exit code 2 before the branded token step. `auto-changed-since: true` now also resolves `github.event.merge_group.base_sha` on `merge_group` events when `changed-since` is unset.
- **`fallow mutation claims`** (2026-12-09): a new root kind `mutation-claims` with its own `schema_version` `"1"`, and a new input document `MutationClaimsInput` with its own `schema_version` `"1"`. The new error codes are `FALLOW_MUTATION_CLAIMS_INVALID` and `FALLOW_MUTATION_CLAIMS_SNAPSHOT_FAILED`. The change is additive. No other envelope changes.
- **`fallow mutation laws`** (2026-12-09): a new root kind `mutation-laws` with its own `schema_version` `"1"`, and a new input document `MutationLawsInput` with its own `schema_version` `"1"`. The new error code is `FALLOW_MUTATION_LAWS_INVALID`. The change is additive. No other envelope changes.
- **`fallow mutation verify-tests`** (2026-12-09): a new root kind `mutation-verify-tests` with its own `schema_version` `"1"`. The new error codes are `FALLOW_MUTATION_VERIFY_TESTS_INVALID` and `FALLOW_MUTATION_VERIFY_TESTS_SNAPSHOT_FAILED`. The command exits with code 1 when `summary.passed` is false. The change is additive. No other envelope changes.
- **`fallow mutation --survivor-causes` and the kill kind** (2026-12-09): all changes are additive, and no `schema_version` moves. Each `mutants[]` entry of the `mutation` report adds the optional `failure_kind` (`assertion`, `error` or `timeout`) on a `killed` mutant, and the optional object `cause` (`kind`, `wanted`, optional `operands` and `infected_by`) on a `survived` mutant after a `--survivor-causes` run. `summary` adds `killed_by_error`, absent when zero. The envelope adds the optional object `survivor_causes` (`classified`, `unclassified`, optional `error`), present only with the flag. The runtime adds the observer function `o` and the hit ids that start with `o`; the instrumentation reserves the name `__fallow_m_o`. The score, the statuses and the exit codes do not change.
- **`health --top` cuts `large_functions`** (2026-11-26): `--top N` now keeps the first N rows of `large_functions`, in the project report and in each `--group-by` group, as it already did for `findings`, `file_scores`, `hotspots` and `targets`. The rows stay sorted by line count, so the cut keeps the largest functions. The report and each group add the optional count `large_functions_omitted`, directly after the table and present only when `--top` cut a row. A run without `--top` gives the same JSON as before. With `--lean`, the count adds the rows that the lean cap cut. No `schema_version` moves. The MCP tools `check_health`, `check_runtime_coverage`, `get_hot_paths`, `get_blast_radius`, `get_importance` and `get_cleanup_candidates` pass `top` through, so their bounded results get smaller.
- **The `interrupted` completion reason of `fallow mutation`** ([#6110](https://github.com/fallow-rs/fallow/issues/6110)): a run that a signal stops during the mutant runs prints its report, with the completion `partial` and the new value `interrupted` in `completion.reasons`. Before, such a run printed no report in most cases, and a printed report showed the stopped mutants as `runtime_error`. Each mutant whose run did not end before the signal is now `pending`. A run that no signal stops never has the value, so its JSON does not change. The `mutation` `schema_version` stays `"2"`, as for the earlier reason values `mutant-time-cap` and `sampled-out`: `completion.reasons` is an open set, an explicit exception to the enum-value rule above, like `workspace_diagnostics[].kind`. A reason only explains why a run is `partial`, and `completion.status` carries the decision, so a consumer that does not know a reason loses nothing. `docs/output-schema.json` lists each reason that Fallow can emit, so validate a report against the schema of the version that wrote it, and treat an unknown reason as "some limitation".
- **Size comparisons of `fallow mutation`** ([#8027](https://github.com/fallow-rs/fallow/issues/8027), 2026-12-30): the skip reason `proven-comparison` also covers the `!=` and `==` swaps of a zero comparison on the size of a proven array, string, `Map` or `Set`, such as `text.length > 0` to `text.length != 0`. `counts.total` and the number of survivors can decrease, and the score can increase. Each other mutant keeps its id. No field and no reason is new.
- **Equivalent mutants of `fallow mutation`** ([#6810](https://github.com/fallow-rs/fallow/issues/6810), 2026-12-22): a plan and a run leave out the mutants that a syntactic rule proves equivalent to the original or to another mutant, so `counts.total` and the number of survivors can decrease and the score can increase. Each other mutant keeps its id, so the ID epoch does not move and cache entries stay valid. A saved report of an older version, or of a run with one operator, can hold a mutant that a new plan leaves out. `inspect`, `inspect --replay` and `--recheck` accept such a mutant, because the rules do not apply to a mutant that a command names by its id. `--compare` lists it as removed. A `--recheck` that does not select it leaves it out of the merged report. `fallow mutation --plan --skipped` adds the optional array `skipped` (`mutant_id`, `operator`, `reason`, `location`, `change`) and the optional object `counts.skipped_by_reason` to the `mutation-plan` envelope. Both are absent without the flag, and the `mutation-plan` `schema_version` stays `"1"`. The reasons are `identity-operand`, `literal-truth`, `void-operand`, `bare-string`, `proven-comparison` and `never-nullish`. The MCP tool `mutation` with kind `plan` adds the optional parameter `skipped`. `fallow mutation test-run` with `--plan` now exits with code 2. Before, it ignored `--plan` and ran the test command.
- **The `reverted-change` mutation operator** (2026-12-09): the opt-in operator `reverted-change` is a new value of `--operators`, of the `mutation.operators` config key and of the MCP `operators` parameter. A run that does not name it gives the same mutants, the same ids and the same JSON as before. A run that names it adds the optional object `reverted_changes` (`counts`, `changes[]` with `mutant_id`, `file`, optional `function` and `function_line`, `status`, `outcome` and optional `inputs_checked`, `skipped[]`, optional `note`) to the `mutation` report. Its mutants stay in `mutants[]` but leave `summary`, `functions[]`, the `mutation-min-score` gate, `mutation-tasks`, the export, `compare` and the kill matrix. The `skipped[]` reasons are `signature-changed`, `kind-changed`, `body-form-changed`, `directives-changed`, `empty-body`, `hoisting-changed` and `base-does-not-fit`. The `change` of such a mutant uses the new placeholders `<function body>` and `<base body>`. The `mutation` `schema_version` stays `"2"`.
- **`fallow mutation --typecheck=all`** (2026-12-22, [#7164](https://github.com/fallow-rs/fallow/issues/7164)): all changes are additive, and no `schema_version` moves. `--typecheck` takes an optional value, `survivors` or `all`; without a value it is `survivors`, as before. `mutation.typecheck` accepts `true` and `false` as before, and also the strings `"survivors"` and `"all"`. A programmatic request and a serialized config keep the boolean form for the two earlier modes, and only `all` is a string. The `typecheck` object of the `mutation` report adds the optional field `mode` (`survivors` or `all`). In the `all` mode it also adds the optional fields `prechecked`, `compile_errors_before_tests`, `unchecked_before_tests` and `precheck_ms`, and `errors[]` can have the new code `typecheck-before-tests-failed`, which does not make the run partial. In the `all` mode only, a mutant with the status `compile_error` can have run no test. Such a mutant has the new field `rejected_before_tests: true`, and `summary.counts` and `functions[].counts` add `compile_error_before_tests`. Both fields are absent when no such mutant exists. The statuses, the score and the exit codes of the other modes do not change.
- **The `constant-parameter` mutation hint** (2026-11-11): `MutantEquivalenceHint` adds the value `constant-parameter`. A `negate-condition` survivor in the `mutation` report, and its entry in `mutation-tasks`, can carry it in the optional field `equivalence_hint`. The field stays absent for each other mutant, so a run without such a survivor gives the same JSON. `typecheck.hinted` counts only `type-non-nullish`. No `schema_version` moves.
- **The `nullish-fallback` mutation operator** (2026-11-11): the opt-in operator `nullish-fallback` is a new value of `--operators`, of the `mutation.operators` config key and of the MCP `operators` parameter. A run that does not name it gives the same mutants and the same ids as before. The `mutants[].operator` field of the `mutation` report is a string, and `change` uses the existing placeholder form (`{"from": "?? <expression>", "to": ""}`). A `nullish-fallback` survivor can get the existing `equivalence_hint` value `type-non-nullish`. No `schema_version` moves.
- **Witnesses of `fallow mutation --record-args values`** (2026-11-10): each `mutants[]` entry of the `mutation` report adds the optional object `witness` (`verdict`, optional `input_id`, `inputs_checked`, optional `reason`), with no argument value. Each `tasks[]` entry of `mutation-tasks` adds the optional object `witness` with the same fields, `replay_command`, and the optional cached `args`, `original` and `mutant`. No `schema_version` moves. The MCP tool `mutation_tasks` gives the same packets.
- **`fallow mutation --record-args`** (2026-11-10): the `mutation` envelope adds the optional object `recording` (`mode`, `saved`, optional `error`, and `functions[]` with `file`, `export`, `input_count` and `not_replayable[]`), present only with `--record-args`. It holds counts and a fixed set of reasons, never argument values. The `mutation` `schema_version` stays `"2"`. The `replay` object of `mutation-inspect` adds `inputs_checked` and the optional `input.input_id`, and `input.source` adds `recorded`; consumers must accept an enum value that they do not know. The runner protocol adds the request `record`, the response `record_result` and the capability `record`.
- **`fallow mutation inspect --replay`** (2026-11-10): the `mutation-inspect` envelope adds the optional object `replay`, present only with `--replay`. Its `verdict` is `witness`, `no_witness_found`, `unstable`, `timeout`, `not_callable` or `not_replayable`, never `equivalent`. The `mutation-inspect` `schema_version` stays `"2"`. The runner protocol adds the request `replay`, the response `replay_result`, the capability `replay` and the versioned `replay` contract (version 1). The new error codes are `FALLOW_MUTATION_REPLAY_STALE`, `FALLOW_MUTATION_REPLAY_UNSUPPORTED` and `FALLOW_MUTATION_REPLAY_FAILED`.
- **Covering test counts and the `recheck` command of `fallow mutation tasks`** (2026-12-22, [#6812](https://github.com/fallow-rs/fallow/issues/6812)): each `tasks[]` entry of `mutation-tasks` adds two optional fields. The MCP tool `mutation` with kind `tasks` gives the same fields.
  - `covering_tests` lists the files of `covering_test_files` as objects with `file` and `tests`. The highest count is first. The field is absent when no test reached the mutant.
  - `recheck` is the shell command that runs the mutant again. The field is absent for a stale task.
  - `covering_test_files` does not change, and the `mutation-tasks` `schema_version` stays `1`.
- **`fallow mutation tasks`** (2026-11-05): a new root kind `mutation-tasks` with its own `schema_version` `"1"`, and a new read-only MCP tool `mutation_tasks`. The change is additive. No other envelope changes.
- **`fallow mutation --compare`** (2026-11-06): the `mutation` envelope adds the optional object `compare`, present only for a complete `--compare` run. No `schema_version` moves. The new error code is `FALLOW_MUTATION_COMPARE_INCOMPLETE`.
- **The merged report of `fallow mutation --recheck`** (2026-11-10): all changes are additive. Each `mutants[]` entry of the `mutation` report adds the optional boolean `carried`, present only when it is `true`. The `recheck` object adds the count `carried` and the optional array `stale_files`. The schema keeps `carried` optional, so a saved recheck report from an older version still validates. A recheck now gives a mutant that it did not select its earlier result. `prune_reason` `not-selected` stays only for a mutant of a run file without an earlier result that applies. A recheck without `--mutant` also replaces the `--report` file. No `schema_version` moves.
- **`fallow mutation --recheck`** (2026-11-05): the `mutation` envelope adds the optional object `recheck`, present only for a `--recheck` run. A `--recheck` run also gives the new `prune_reason` value `not-selected`. The field `prune_reason` is a string, so no `schema_version` moves. The new error codes are `FALLOW_MUTATION_SOURCE_CHANGED`, `FALLOW_MUTATION_NON_TEST_CHANGE` and `FALLOW_MUTATION_NOTHING_TO_RECHECK`.
- **Constant parameters** (2026-11-11): the dead-code envelope (grouped and ungrouped, CLI and programmatic) gains the optional `constant_parameters` array and the optional `summary.constant_parameters` count, for the opt-in rule `constant-parameter`. Both are absent while the rule finds nothing, so a run with the rule `off` keeps the same JSON. The array holds a brand-new finding type, so no `schema_version` moves. The `reason` enum holds `identical-argument`, `never-passed` and `unused-default`. Syntactic mode reports `unused-default` without `evidence` when each visible call passes a defined literal or object literal for a defaulted identifier parameter; an existing syntactic baseline can show new `unused-default` findings after the upgrade without moving `schema_version`. Type-aware mode adds `unused-default` for non-literal arguments whose type excludes `undefined` and findings on methods of exported classes; such a finding carries the optional `evidence` (`type-aware`), and its `function_name` is `Class.method`. `_meta.type_aware` gains the optional object `call_evidence`, with an `elapsed_ms` duration like the other type-aware timings. SARIF puts `evidence` in the result properties of such a finding only. A baseline that a run without type-aware mode saves does not hold type-aware-only findings, so a type-aware run reports them as new, as it does for each other finding that semantic evidence adds. A finding about one key of an object-pattern parameter carries the optional `option_key`, and `value.kind` is `binding` when each call names the same `const` with a literal initializer or the same enum member. The rule was not released before these values, so none of them moves `schema_version`. A reason value added after the first release will move it. The shared `actions[].type` enum gains `review-constant-parameter` for the new finding type only. SARIF and CodeClimate add the rule `fallow/constant-parameter`; the SARIF rule catalog lists it on each run, as it lists each other rule.
- **Deprecated exports in use** (2026-09-24): the dead-code envelope (grouped and ungrouped, CLI and programmatic) gains the `deprecated_exports_in_use` array and the required `summary.deprecated_exports_in_use` count. The CLI always emits both. The schema keeps the array optional, so a saved envelope from an older version still validates and loads through `fallow report --from`. The array holds a brand-new finding type, so no `schema_version` moves under the additive rule above. A validator that pins the exact key set of `summary` must add the new key. `unused_exports[]` and `unused_types[]` entries gain two additive optional fields, `deprecated` (always `true` when present) and `deprecated_reason` (a plain-text string of up to 200 characters). Both are absent when the export has no `@deprecated` tag, and `deprecated_reason` is also absent for a bare tag, so a run over code without the tag is byte-identical apart from the new array and count. The new `actions[].type` value `migrate-deprecated-export` appears only on the new finding type. The rule defaults to `off`.
- **Dead-code findings carry their gate severity** (2026-09-23): each dead-code finding may carry an additive optional `effective_severity` field, `error` or `warn`. The value is the rule severity after `overrides[].rules` resolve for the path of the finding (empty catalog groups and dependency overrides resolve for the file that declares them), and `--fail-on-findings` raises counted warnings to `error`. Component-health warnings remain advisory. The `fallow dead-code` findings gate fails when a finding is `error`; other gates (regression, stale baseline) decide on their own inputs. The `fallow audit` `new-only` gate fails only on introduced findings, so an inherited `error` finding does not fail the audit, and the combined command exits 0 for machine formats unless `--fail-on-findings` or `--ci` is set. The field is on the `dead-code` / `check` envelope, the `dead-code-grouped` envelope and the dead-code section of `audit` and the combined envelope. It is not in `required`, so `schema_version` does not change. It is not part of finding identity, baseline keys or fingerprints, so a change of rule severity does not make a finding new. SARIF, CodeClimate and `github-annotations` read the field in the direct run and in `fallow report --from`. When the field is absent (JSON from an older version), they use the earlier rule-based level. Policy violations keep their own `severity`. Component-health enforcement is described below. These findings carry their resolved rule severity, so `fallow report --from` renders saved levels without the original config. Their warnings remain outside issue totals and error gates, including with `--fail-on-findings`.
- **One row for each prop-drilling chain** (2026-12-24): in the JSON of bare `fallow` and `fallow audit`, the `health` section omits each chain that the `dead_code` section reports with the same `finding_id`. `summary.total_findings` and `summary.by_rule` count the chain one time. A chain that only `health` reports stays, for example when the run skips dead code. The JSON of `fallow health` does not change. No `schema_version` moves, and Fallow 4.0.0 reads the saved report.
- **Opt-in prop-drilling enforcement** (2026-10-11): `prop-drilling` still defaults to `off`. Explicit source-hop `error` severity now gates dead-code, strict combined runs and audit under its selected new-only or all policy. Source-hop overrides can enable the rule while the base setting is off. Warning chains remain advisory even with `--fail-on-findings` and `--ci`, and stay excluded from raw issue counts. Only enforced error chains contribute to `total_findings`, the optional summary counter, native GitHub annotations and summary, and CodeClimate. SARIF respects saved severity; older saved error chains render as errors too. Thin wrappers and duplicate prop shapes follow the explicit-error policy below. Editor diagnostics remain hints. Dead-code baselines now save prop chain occurrences with stable source/component/prop identity and load older baselines lacking the collection. Duplicate imported occurrences preserve their counts through filtering, pruning and growth comparison. A chain rerouted through different downstream hops retains its source identity; the detector still abstains on ambiguous branching. Enforced chains survive file and line scopes touching any hop while keeping the source annotation. Advisory warning file scopes remain source-owned. Empty imported hop lists never invent report locations.
- **Explicit component-health errors enforce gates** (2026-10-26): `thin-wrapper` and `duplicate-prop-shape` default to `off`. Explicit `error` severity gates dead-code, strict combined runs and audit under its selected new-only or all policy. Per-file overrides resolve against the component that owns the finding and can enable a rule whose base setting is off. Warning findings remain advisory, including with `--fail-on-findings` and `--ci`. Only explicit errors contribute to `total_findings`, native GitHub annotations and summary, and CodeClimate (`major`). SARIF uses saved finding severity, including errors, and the configured rule level for `defaultConfiguration.level`. This replaces the earlier warning cap for these families. The optional `summary.thin_wrappers` and `summary.duplicate_prop_shapes` counters count errors and are omitted when zero, so `schema_version` is unchanged. Current and historical saved reports remain accepted: replay normalizes older totals that excluded these errors while preserving recorded gate outcomes. Findings without saved severity remain visible in SARIF at `warning` when no config is available. Dead-code baselines save component occurrences and accept older baselines without these collections. Editor diagnostics retain hints.
- **Compact and markdown list component-health findings** (2026-09-28): the full reports (`human`, `json`, `sarif`, `compact` and `markdown`) now all list `prop_drilling_chains`, `thin_wrappers` and `duplicate_prop_shapes`. Compact adds `prop-drilling:`, `thin-wrapper:` and `duplicate-prop-shape:` lines. Markdown adds the "Prop drilling", "Thin wrappers" and "Duplicate prop shapes" sections, also when no counted issue is found. Advisory findings still do not count toward `total_findings`. With `--group-by`, the human and markdown group headers name them next to the issue count, for example `src (0 issues; 3 health signals: 3 duplicate prop shapes)`. Explicitly enforced component-health findings appear in native CI reports; advisory placement follows the enforcement contract above. LSP component-health diagnostics retain hints.
- **Compact re-export cycles carry a line** (2026-11-21): a compact `re-export-cycle:` line has a line field after the path, as a `circular-dependency:` line has. The shape is `re-export-cycle:<path>:<line>:<chain>`, for example `re-export-cycle:src/a.ts:4:src/a.ts <-> src/b.ts`. The line is the line of the re-export in the first file that closes the cycle, and `0` when it is not known. A script that splits the line on `:` and reads the chain as the third field must read the fourth field. The JSON, SARIF and CodeClimate output does not change.
- **Grouped dead-code JSON carries the load data key abstain** (2026-09-28): the `dead-code-grouped` envelope gains the additive optional root field `unused_load_data_keys_global_abstain`, serialized only when `true`, like the flat `dead-code` envelope. The abstain has no file, so it is on the root and never in a group. Before, a grouped run did not show that the `unused-load-data-key` rule abstained. The field is not in `required`, so `schema_version` does not change.
- **`fallow report --from` states when it falls back to the config for a level** (2026-09-24): each dead-code finding of a current saved report carries `effective_severity`, so its SARIF, CodeClimate, comment and review level does not depend on the config at render time, also for an `overrides[].rules` split. Two levels still come from the config: the level of a finding without `effective_severity` (a report from an older version), which uses the base rules and not `overrides[].rules`, and the SARIF rule `defaultConfiguration.level`. When no config is found (no `--config` and no config file at `--root`), the default rules set these levels, and `report --from` prints a `note:` line on stderr: one for findings without a saved severity, and one for SARIF rule default levels that differ from a saved finding level. Pass `--config` with the config of the original run to use its rules. When the config sets the rule of a saved finding without `effective_severity` to `off`, the finding renders at SARIF level `warning` and CodeClimate `minor`, where an earlier version stopped with an internal error. The stdout document does not change shape.
- **Complexity findings carry their gate severity** (2026-09-23): each complexity finding (`findings[]` on the `health` envelope and on the health block of the `audit` and combined envelopes) may carry an additive optional `effective_severity` field, `error` or `warn`, next to the band in `severity`. The rules `complexity-cyclomatic`, `complexity-cognitive` and `complexity-crap` (default `error`) set it, with `overrides[].rules` resolved for the path of the finding. The most severe rule of the kinds in `exceeded` wins, and a finding whose contributing kinds are all `off` is not reported. The `fallow health` findings gate, the `health-findings` and `health-min-severity` entries of `gate_outcomes` and the audit verdict count only `error` findings; a `warn` finding gives audit verdict `warn`. The field is not in `required`, so `schema_version` does not change, and it is not part of health baseline keys, audit keys or fingerprints. SARIF, CodeClimate and `github-annotations` take the level of a complexity finding from the field in the direct run and in `fallow report --from`: this is a level change for default configs, because a blocking `moderate` finding now shows as `::error`, SARIF `error` and CodeClimate `major`. When the field is absent (JSON from an older version) or has an unknown value, the renderers keep the earlier band-based level. An older binary warns about the three rule names as unknown keys and ignores them.
- **`--fail-on-findings` raises `warn` complexity findings** (2026-09-24): with `--fail-on-findings` (or `--ci`, which sets it), `fallow health` and the bare `fallow` command write `effective_severity: "error"` on a complexity finding whose `complexity-*` rule is `warn`, as the flag already does for dead-code findings. The `health-findings` gate then fails on it, so such a run exits 1 where it exited 0. `fallow audit` keeps its own verdict semantics and ignores `--fail-on-findings` for dead-code and complexity findings. The Action and GitLab template pass this flag only on request. The JSON shape does not change.
- **Tailwind arbitrary-value exclusions** (2026-11-10): the new `health.tailwindIgnorePatterns` config key (a regex array, default empty) excludes matching normalized tokens from `tailwind_arbitrary_values`, its summary counts, `tailwind-arbitrary-value` findings and CVA `css-token-drift`. Output schemas do not change. An invalid regex fails config load with exit code 2. An older binary rejects the key as unknown, so pair it with `minimumVersion`.
- **File-length findings** (2026-10-28): the new `health.maxFileLines` config key, the `--max-file-lines` flag of `fallow health`, and `thresholdOverrides[].maxFileLines` add an opt-in file-length check. The default is `0` (off), so a run without the key gives the same output as before. When it is on, a file with more physical lines than the ceiling is a complexity finding in `findings[]` with the new `exceeded` value `file_lines`, the name `<file>`, `line: 1`, the line count in `line_count`, `cyclomatic: 0`, `cognitive: 0`, and the new optional field `max_file_lines`. A consumer that matches `exceeded` with a closed list must accept the new value. `summary.max_file_lines_threshold` is a new optional field, and `summary.functions_above_threshold` counts file-length findings too. The new `complexity-file-lines` rule (default `error`) sets the gate severity. Its actions are the new `split-file` type and `suppress-file`. SARIF and CodeClimate use the new rule id `fallow/long-file`. Audit attribution, health baselines and audit keys treat the finding like a function finding with the identity `complexity:<path>:<file>`. The audit base snapshot cache version changes, so the first audit after the update rebuilds its base snapshot. An older binary rejects `maxFileLines` as an unknown key, so pair it with `minimumVersion`, and warns about the `complexity-file-lines` rule as an unknown key.
- **Root envelope definitions name `kind`** (2026-11-20, [#4846](https://github.com/fallow-rs/fallow/issues/4846)): each definition that a `FallowOutput` branch references (for example `CheckOutput`, `DuplicationOutput`, `HealthOutput`, `AuditOutput` and `FeatureFlagsOutput`) has the optional property `kind`, with the `const` value of its branch. The root branches already required `kind`, so a document that validated before still validates. An envelope nested in another envelope (the `check` block of bare `fallow`) prints no `kind`, so the property is not required. The generated TypeScript types gain `kind?: "<value>"`. In `fallow schema`, the `unused-catalog-entry` row now has `suppressible: true` and `suppress_comment: "# fallow-ignore-next-line unused-catalog-entry"`, the YAML comment that the detector already read. The JSON output of the commands does not change, and no `schema_version` moves.
- **Health baseline severity tightening and growth dominance** (2026-12-10, [#6157](https://github.com/fallow-rs/fallow/issues/6157)): `summary.baseline_staleness` on `health` (and the health section of bare `fallow` and `audit`) gains the additive optional integer `tightenable_entries`. It counts matched baseline slots whose saved severity bucket is higher than the current finding it covered. `dead-code` and `duplication` omit it. `matched_entries`, `stale_entries`, `stale`, and `warning` keep their meanings. When `tightenable_entries > 0` on an unscoped run, `gate_trips` becomes `true`, `--fail-on-stale-baseline` exits `1` (unless `--report-only` is set), and `gate_outcomes["stale-baseline"]` reports `fail`. In `fallow config baselines prune --format json`, each item in `files[]` gains the required array `tightened` with entries `{ key, from, to, count }`. `removed[]`, `entries_before`, and `entries_after` keep their meanings, and health prune counts stored slots across every map it prunes so `entries_before - entries_after == sum(removed)` holds for both count and identity baselines. A file with non-empty `tightened` reports status `pruned` (or `would-prune` with exit `1` under `--check`) and rewrites downgraded severity buckets in place. `--fail-on-baseline-growth` compares health count buckets with severity dominance per dimension, so tightening a higher-severity slot down to a lower severity without increasing total or cumulative at-or-above counts is no longer growth. No `schema_version` moves.
- **Long files have their own health baseline category** (2026-11-19): a health baseline records a file-length finding under the new `finding_counts` keys `file_lines_moderate`, `file_lines_high` and `file_lines_critical` (and the same keys in `identity_finding_counts` for `--baseline-mode identity`), not under `complexity_*`. The baseline slot of a function finding that was fixed no longer accepts a file that crosses `maxFileLines`. A save also writes the new top-level field `file_lines_categories: true`. A baseline without this field was saved before this change: `--baseline`, `audit.healthBaseline` and `fallow config baselines prune` read it as it was saved, with long files in `complexity_*`, so it reports the same findings as the previous release. Such a file keeps the old behavior, where a long file can use the slot of a fixed function, until it is saved again. On that save, the shrink-only baseline check does not count a long file that moves from `complexity_<severity>` to `file_lines_<severity>` of its `identity_finding_counts` bucket (`<path>\0<file>`) as growth. In `finding_counts`, a bucket also holds function findings, so the check reports the new `file_lines_<severity>` count there as growth once. An older binary ignores the new field and keys, so it reports the long files of a baseline that this version saved as new.
- **`finding_id_query` on the dead-code envelope** (2026-09-29): `fallow dead-code --finding-id <id>`, the MCP `analyze` parameter `finding_ids`, `fallow_api::DeadCodeOptions::finding_ids` and the Node option `findingIds` report only the requested findings, and the dead-code envelope (ungrouped and grouped) gets an additive optional `finding_id_query` object: `requested`, `found`, `missing`, `filtered`, `conclusive`, `inconclusive_reasons` and `analysis_fingerprint`. A consumer stores `analysis_fingerprint` with its verdict; a later query with another fingerprint is unknown, even when `conclusive` is true. `baseline_staleness.scope_reasons` and `inconclusive_reasons` also gain the value `include-entry-exports`; both sets are open. The object is absent when the run received no id, so every existing consumer sees the same wire shape. `inconclusive_reasons` is an open kebab-case set; read an unknown name as "not conclusive". A missing id in a conclusive run means "fixed, suppressed, or ignored by config", never "unknown"; a missing id in a run that is not conclusive is unknown. Production mode, from the flag or the project config, makes every answer not conclusive. The field is not in `required`, so `schema_version` does not change.
- **Dead-code findings carry a stable `finding_id`** (2026-09-28): each dead-code finding (every array of the `dead-code` / `check` envelope, the `dead-code-grouped` envelope and the dead-code section of `audit` and the combined envelope, `stale_suppressions` included) may carry an additive optional `finding_id` string of the form `dc1:<rule>:<16 hex digits>`. The hash input is the rule token plus the subject of the finding: root-relative paths and raw symbol names, never a line or a column. A line shift, a reformat or a reorder keeps the id. A rename of the file or the symbol, or another rule, gives a new id. When findings of one type share a subject (for example a static and an instance member with one name), the first in line order keeps the base id and the finding at sorted position `k` gets `~k`. The analysis stamps the ids on the full result set before the workspace, scope, changed-file, ignore, baseline and rule filters, so a filter never changes the id of a kept finding. A finding that is absent from a scoped or differently configured run is unknown in that run, not resolved. The field is not in `required`, so `schema_version` does not change; it becomes required at the next planned schema bump. Security findings keep their own `finding_id`. SARIF (the `fallowFinding/v1` key), LSP diagnostics (`data.findingId`), CodeClimate fingerprints and CI review markers read it, and dead-code baseline and audit keys use its canonical key (see the entries below). `fallow report --from` does not recompute a missing id: a saved report without ids keeps the legacy CodeClimate fingerprint.
- **Audit clone groups mark the new copy, and audit SARIF grades clone results** (2026-11-30, issue #5016): in `fallow audit --format json` and the MCP `audit` tool, each instance of a clone group whose key the base does not have may carry an additive optional `added` boolean: `true` when the change added a line inside the instance. Each span of `clone_regions[].instances[]` may carry the same mark. Each audit clone group may carry an additive optional `effective_severity` (`error` or `warn`), the `introduced-clone-group` severity after `overrides` (the most severe result over the files of the instances); it is absent when the rule is `off`. `schema_version` does not move. In `fallow audit --format sarif`, the level of a clone instance result follows the group: a group that counts for the verdict (gate `new-only`: `introduced: true`; gate `all`: every group) takes `error` or `warning` from `effective_severity`; in such a group, instances without `added: true` take `note` when another instance has it; a group that does not count takes `note`; a group without `introduced` (no base) counts; a group without `effective_severity` keeps `warning`. A new copy under `introduced-clone-group: error` now gives an `error` alert, so the default code scanning check of a pull request can fail on it. Each result gains `relatedLocations` (the other instances of the group) and the property bag keys `introduced` and `added`. Locations and fingerprints keep their bytes, so code scanning keeps each alert. `fallow report --from` reads the same fields from a saved audit and gives the same levels; a saved audit of an older version keeps `warning`. `fallow duplication --format sarif` does not change.
- **Audit CodeClimate and GitHub annotations grade clone instances** (2026-12-01, [#5563](https://github.com/fallow-rs/fallow/issues/5563)): `fallow audit --format codeclimate` and `fallow audit --format github-annotations` now take the level of each clone instance from the grade of the audit SARIF output (see the entry for issue #5016). Before, each CodeClimate clone issue had the severity `minor`, and each annotation was a `::warning`. Now the SARIF level `error` gives the CodeClimate severity `major` and an `::error` annotation. `warning` gives `minor` and `::warning`. `note` gives `info` and `::notice`. So the new copy of an introduced group under `introduced-clone-group: error` is `major` and `::error`, and its old copy is `info` and `::notice`. The audit PR comment and review comments read the same CodeClimate issues, so the new copy now has the label `error` there. The heading of the PR comment takes the more severe of the verdict and the issue severities. A clone issue is `major` only when its group fails the verdict, so the heading does not change. The check-run annotations of the PR decision follow the same severities: the new copy is a failure, and an old copy is a notice, not a warning. The CodeClimate fingerprints and all other fields keep their bytes, so GitLab Code Quality keeps each issue and shows only the new severity. `fallow report --from` gives the same levels from a saved audit. A saved audit without `effective_severity` keeps `minor` and `::warning`. `fallow duplication` and the combined output do not change. The jq annotation renderer of the Action serves only binaries without `fallow report`, so it does not change.
- **SARIF run categories of multi-analysis documents** (2026-11-11): GitHub code scanning reads `automationDetails.id` as `category/run-id`, with the category before the last `/`, and rejects two runs with the same tool and category. Each run of a multi-analysis SARIF document now has an `automationDetails.id` that ends with `/`, so the full id is the category. Bare `fallow --format sarif` (and `fallow report --from` of a bare report) gives `fallow/dead-code/`, `fallow/duplication/` and `fallow/health/`. `fallow audit --format sarif` (and `fallow report --from` of an audit report) gives `fallow/audit/dead-code/`, `fallow/audit/duplication/`, `fallow/audit/health/` and `fallow/audit/diff-risk/`. The dead-code and health runs had no id before, and the duplication and diff-risk ids had no trailing `/`. The `category:` input of `upload-sarif` applies only to a run without an id, so a workflow category no longer applies to these runs. GitHub shows the findings under the new categories. Alerts of the old category can stay open until you delete that configuration. The SARIF of a single command, such as `fallow dead-code --format sarif`, still has no id. SARIF has no `schema_version`, so no version moves.
- **Dead-code SARIF results carry `partialFingerprints["fallowFinding/v1"]`** (2026-09-28): the value is the `finding_id` of the finding. The key is additive. `tools.fallow.fingerprint/v1`, `primaryLocationLineHash/v1` and every other SARIF field keep their bytes, so GitHub code scanning keeps each open alert. The run-level uniqueness pass rewrites only the two location-based keys, because finding ids are unique by construction. A finding that gives one result per location (`unlisted-dependency` per import site, `duplicate-export` per location) has no key on its results, because a partial fingerprint identifies one result. A finding without an id (a report from an older version rendered by `fallow report --from`) has no key: the key is absent, not empty and not null. Security SARIF keeps `fallowSecurity/v2` and does not get the new key.
- **Dead-code CodeClimate fingerprints no longer move with the line** (2026-09-28): the `fingerprint` of a dead-code CodeClimate issue is now the FNV-1a 64 hash of its `finding_id`, as 16 lowercase hex digits. The kinds with one issue per location add the location path to the hash input: `unlisted-dependency` hashes its id plus the path of the import site, and `duplicate-export` hashes the rule, the export name and the path (not its full id, which changes when a location is added or removed). Only locations with the same path also add their position among those locations. A location added or removed in another file therefore keeps the fingerprints of the other locations. The old fingerprint held the line for exports, members, unresolved imports, duplicate exports, unlisted-dependency sites and stale suppressions. The old fingerprint of a dependency finding held no manifest path, so the same package unused in two workspaces gave two issues with one fingerprint; they now have two fingerprints. The hash covers the full id, so the `~k` tiebreak suffix keeps two findings apart, and the 16-hex form stays valid for GitLab Code Quality and for the review marker regex. Health, duplication and security fingerprints do not change. A finding without a `finding_id` (a saved report from an older version, rendered with `fallow report --from`) keeps the legacy fingerprint. The CodeClimate wire shape does not change and no `schema_version` moves. Consequence: a consumer that keys on the CodeClimate fingerprint, for example the GitLab Code Quality widget, sees each dead-code finding as resolved and as new once, on the first run after the upgrade. After that, a line shift keeps the issue. Review comments now close with `<!-- fallow-fingerprint:v3: <fp> -->` instead of the `v2` marker, and each `review-github` / `review-gitlab` comment carries an additive optional `legacy_fingerprint` when the old value is different. `marker_regex` now matches the `v2` and the `v3` marker. For one release, `fallow ci post-review` and `fallow ci reconcile-review` match an open thread with a `v2` marker through `legacy_fingerprint`: they do not post a second thread for the same finding, and they do not resolve the thread as stale. There are no duplicate review threads on the first run after the upgrade. A `v2` thread stays open until its finding goes away or its old line-based value changes; after that the finding gets one new `v3` thread, which then survives line shifts. An integration that posts from the envelope itself should match a captured marker value against `fingerprint` and against `legacy_fingerprint`. An older binary does not read the `v3` marker, so do not downgrade the binary after a run that wrote `v3` markers on an open PR or MR.
- **A stale baseline reaches the review surfaces**: the sticky pull-request comment, the GitLab merge-request note and the two review bodies carry a baseline advisory clause in the status blockquote they already used for the type-aware message and the gate inventory. It is conditional: present when the run's `baseline_staleness` reports `warning` as `zero-overlap` or `partial`, or reports `gate_trips: true`, and absent otherwise, so a run with no baseline and a run whose baseline matched everything are byte-identical to a pre-change run. A multi-section envelope carries up to three baselines and gets one sentence per loaded baseline, each naming its section. The fact clauses match the GitHub job summary word for word; the remedy clause names a whole-project run rather than a channel, because one renderer serves both providers and cannot know whether the reader re-saves through the `save-baseline` input, `FALLOW_SAVE_BASELINE` or `--save-baseline`. The clause order inside the blockquote is type-aware message, then baseline advisory, then gate inventory, joined by a space on one line. `fallow report --from` produces the same bytes as the direct `--format` run, which the parity suite pins. One shape differs. A bare combined run renders its own multi-gate comment presentation. That presentation carries no baseline advisory clause. On a combined envelope the clause reaches a comment only through `fallow report --from`. The single-analysis commands carry it on both paths. The combined-comment bullet below states the full difference.

- **The pull-request decision surface lists every armed gate**: `fallow-pr-decision/v1`'s `gates` array gains one additive row per `gate_outcomes` entry, appended after the command row, which keeps its place and its `scope: "new code"`. A gate row carries `id` as the gate name exactly as the envelope spells it, a display `label` (an unrecognised name from a newer build degrades to its kebab spelling read as words rather than being dropped), `observed` as the numbers the gate compared or the status word when it compared none, `threshold` when the gate has one, and `scope: "this run"`, because a gate verdict is not scoped to the change. `status` maps `fail` plus `enforced` to `failure`, `fail` without `enforced` to `neutral`, `warn` to `neutral`, `skipped` to `skipped`, `pass` to `success`, and any status this build does not recognise to `neutral`, never to `success`. The surface's own `conclusion` comes from the command or per-area rows. A tripped gate never makes it `failure`, so an advisory check does not become a merge blocker, and the integrations still own the failing exit. The next entry describes when `success` becomes `neutral`. One consequence for `fallow ci post-check-run --split-gates`, which publishes one commit status per row: a repository using that flag gains a new `Fallow / <gate>` context per entry, and every run now has an entry for the default exit rule of its command. Nothing is renamed and neither integration passes `--split-gates`, so the default paths are unaffected.

- **The decision surface does not report success without evidence** (2026-12-23, [#7451](https://github.com/fallow-rs/fallow/issues/7451)): the `conclusion` of `fallow-pr-decision/v1` is `neutral`, not `success`, in three cases. An enforced gate failed without a finding: the `title` is `Quality gate failed`. An audit found no changed file against its base, or its verdict gate has the status `skipped`: the `title` is `No change checked`. The run exited non-zero without a failed gate, for example because `--fail-on-stale-baseline` cannot judge a baseline in a changed-files run, or its mutation run failed: the `title` is `Quality gate not complete`. In the last two cases the command row is also `neutral`, so `--split-gates` posts no green status for it. `check_summary` in the comment envelope follows the same rule. `fallow ci post-check-run` sends the value to GitHub. GitHub accepts `neutral` for a required check, so use the workflow job as the required check. Values that were `neutral` or `failure` stay the same.

- **A dead-code report says whether the analysis saw everything** (2026-12-27): the `dead-code` and `dead-code-grouped` roots gain the additive optional object `analysis_coverage`, with `complete` and `blind_spots[]`. Each entry has `kind`, `origin`, `count`, `affects` and `pointer`, a JSON Pointer to the member that holds the detail. The object repeats facts of the same report: the `workspace_diagnostics[]` entries for a source file that the run did not read or with `degrades_analysis: true`, type-aware evidence that is incomplete or lacks types, and a project-wide abstention of `unused-load-data-key`. `excluded-by-default-ignore` is not a blind spot. `request_outcomes` stays separate, because a request that was not applied gives a wider report. `complete` is `true` exactly when `blind_spots` is empty. The value sets of `kind` and `affects` are open. No finding, gate or exit code reads the object, and no `schema_version` moves. The `architecture` report, the sections of combined and audit reports, and `--summary` reports do not carry it.

- **`workspace_diagnostics[]` says which entries describe a degraded run**: each entry may carry an additive optional `degrades_analysis: true`, omitted when false. It is projected from the same classification that decides whether the CLI prints a stderr line for that kind, so a CI log built from this field and a local non-quiet run say the same thing. Read it instead of hardcoding a kind allowlist: a degrading kind added in a later release then reaches an unchanged consumer. The two unconfigured-check kinds (`boundaries-not-configured`, `rule-packs-not-configured`) answer false on purpose, because they fire in the product's default state on every project that never opted in and would otherwise warn forever; so does `excluded-by-default-ignore`, which reports designed behavior on generated output. A new open-set kind `no-source-files-analyzed` covers the case those exclusions used to hide: the run finished with no source file to analyze at all, so every finding count it reports is zero because nothing was measured rather than because the project is clean. It carries `excluded_file_count`, the built-in-ignore contribution, which is `0` when no pattern took part, because the condition also fires with no exclusion at all (a docs-only repository, a workspace member with no TypeScript, a path filter that matched nothing). It is recorded by source discovery rather than by the CLI's human note, so every envelope built from a diagnostics snapshot carries it, the MCP tools and the programmatic routes included; the human report's existing sentence is unchanged and the condition still produces exactly one line. Both are additive optional and no `schema_version` moves; the new kind is covered by the open-set exception this section already documents for `workspace_diagnostics[].kind`.

- **Unmatched config patterns reach every output**: two new open-set kinds, `ignore-dependencies-glob-unmatched` and `ignore-findings-pattern-unmatched`, each carry `pattern` and report an `ignoreDependencies` glob or an `ignoreFindings` pattern that matched nothing in the dead-code run. Before, only the human output printed a stderr note, so a JSON, SARIF or MCP consumer could not see a typo in the config. The entries are anchored at the project root (`path: "."`), omit `degrades_analysis`, and never change an exit code. They appear on every envelope built from the dead-code result: `fallow dead-code`, the combined root, `fallow audit`, the programmatic dead-code route and the MCP dead-code tool. The `ignoreDependencies` kind is omitted when the run reports no dependency finding: a rule filter without `--only-rules unused-deps`, `--only-rules misplaced-deps` or `--only-rules unlisted-dependency`, a `--file` scope, or every dependency rule `off`. SARIF carries the same entries as `invocations[0].toolConfigurationNotifications[]` of the dead-code run (live output of `fallow dead-code`, the combined run and `fallow audit`, `--sarif-file`, and `fallow report --from`), with `descriptor.id` set to the kind and `properties.setting` and `properties.pattern`. Markdown, `github-summary`, `pr-comment-github` and `pr-comment-gitlab` append an `Unmatched config patterns` section after the findings, and `review-github` and `review-gitlab` add the same section to the summary `body` of the review envelope, before the markers. Human, compact, CodeClimate and `github-annotations` print the stderr note, which now reads these entries, so their stdout does not change. The GitHub Action and the GitLab template also print one warning with the entries in the job log, read from the JSON envelope. `fallow report --from` uses the same place as the live run of each format. The note text is unchanged; before, only the human format printed it. The LSP shows each entry as an information diagnostic (code = kind, message = entry `message`) on the entry in the config file that declares the list, and logs a pattern without a local entry once per changed set. The unmatched state is reset at the start of each dead-code pass, so a long-lived process (watch mode, the LSP, an engine session) does not keep a hit from an earlier pass. No `schema_version` moves; the kinds are covered by the open-set exception above.
- **Redundant config entries reach every output** (issue #3824): three new open-set kinds, `entry-pattern-redundant`, `ignore-dependencies-entry-redundant` and `ignore-patterns-entry-redundant`, each carry `pattern` and report a config entry that matched but changed nothing in the dead-code run: an `entry` pattern whose matched files are all runtime entry points from another source, an `ignoreDependencies` entry that hid no dependency finding, and an `ignorePatterns` glob that excluded no file that a built-in ignore, `.gitignore` or the file type filter does not already skip. An `ignoreDependencies` glob that matches no declared dependency keeps the `ignore-dependencies-glob-unmatched` kind and is not reported twice. The entries follow the unmatched-pattern contract above: `path: "."`, no `degrades_analysis`, no exit code change, the same envelopes, SARIF `toolConfigurationNotifications[]`, the stderr note in human, compact, CodeClimate and `github-annotations`, and the LSP information diagnostic on the config entry. Markdown, `github-summary`, the PR comments and the review summary `body` add a separate `Redundant config entries` section after the `Unmatched config patterns` section, so that section keeps its heading and lines. A `--production` run reports none of the three, and the `ignoreDependencies` kind follows the same dependency-report gate as the unmatched glob. A normal run also leaves out an `ignoreDependencies` entry for a `dependencies` package that a `--production` run could report: the package has no import in the files of that run, or only type-only imports through the root manifest. The GitHub Action and the GitLab template do not print the new kinds in the job log. No `schema_version` moves; the kinds are covered by the open-set exception above.
- **Unmatched cycle allow-list entries reach every output** (issue #4623): the open-set kind `circular-dependencies-allow-unmatched` reports a `circularDependencies.allow` entry that matched no cycle in the dead-code run. It carries `pattern` (the files joined by `, ` in brackets, for the one-line surfaces) and `files` (the entry as written). It follows the unmatched-pattern contract above: `path: "."`, no `degrades_analysis`, no exit code change, the same envelopes, a SARIF configuration notification with `properties.setting` set to `circularDependencies.allow`, the `Unmatched config patterns` Markdown section and the stderr note. A `--production` run and a run with `circular-dependencies` off report none. An entry that the detector cannot check (more than 12 files, or all files in a group of files that import each other where the listing reached 20 cycles or 500,000 search steps) is not reported. An accepted cycle does not count toward the 20-cycle limit. The LSP logs the entry, because the entry has no single string in the config file. The GitHub Action and the GitLab template do not print it in the job log. No `schema_version` moves.
- **A client-server-leak rule with no starting point reaches `workspace_diagnostics[]`** (issue #4430): one new open-set kind, `client-server-leak-no-client-roots`, reports that `client-server-leak` was not `off` but no analyzed file has a top-level `"use client"` directive. The detector starts only from those files, so its zero count measures nothing. The entry has no payload and `path: "."`. The dead-code analyze pass records it. `fallow security` raises a top-level `off` to `warn`, so it always records the entry in such a project. Other commands record it only when the config sets the rule to `warn` or `error`. The `fallow dead-code`, bare `fallow` and `audit` envelopes then carry the entry, but they do not report leak findings. It omits `degrades_analysis` and does not warn on stderr. The `fallow security` human output and `--summary` print one blind-spot line, and MCP adds one root `warnings` sentence. No finding or exit code changes. The kind set is open, so `schema_version` does not move.
- **A production pattern that drops an imported file reaches `workspace_diagnostics[]`** (issue #4498): one new open-set kind, `production-excluded-file-imported`, reports that a built-in production pattern (for example `**/test/**`) excluded a source file that an analyzed production file imports. It carries `pattern` (the built-in glob, verbatim), `file_count` (exact) and `files` (the first five files in path order, project-root-relative). `path` is the first file. The dead-code analyze pass records one entry per pattern, and only in production mode. It sets `degrades_analysis` and warns on stderr. The production patterns, the findings and the exit code do not change. The kind set is open, so `schema_version` does not move.
- **A build output entry with no source reaches `workspace_diagnostics[]`** (issue #6247): one new open-set kind, `build-output-entry-unmapped`, reports a `package.json` script entry in a build output directory (`dist/`, `build/`, `out/`, `esm/`, `cjs/`) that maps to no analyzed source file. It carries `field` (`main`, `module`, `source`, `browser`, `bin` or `exports`) and `entry` (the target as written). `path` is the manifest file (`package.json`, or `deno.json` / `deno.jsonc` for a Deno package). The dead-code analyze pass records the entry only when the package owns a reported unused file and the config has no `entry` pattern, with at most five entries for each run. An entry that resolves to the `source` field of its manifest is not reported. It sets `degrades_analysis` and warns on stderr. The findings and the exit code do not change. The kind set is open, so `schema_version` does not move.
- **React Router client roots for `client-server-leak`** (issue #4582): when the React Router plugin is active, its route modules, its `*.client.*` files and the files under a `.client/` directory are starting points of the rule. A route module is a file that the route config names, the root route, or a route file of the route directory; a helper next to a `route.*` file and a test file are not roots. At each route module that the scan reaches, the root included, only the code that React Router keeps in the client build counts: an import, a re-export or a static env read that only `loader`, `action`, `middleware` or `headers` use is not followed and is not a sink. The `*.server.*` files and the files under a `.server/` directory are `server-only-import` sinks. The `.client` and `.server` markers apply only in the packages where the plugin is active. Such a project can now get findings, and it no longer gets `client-server-leak-no-client-roots`. The finding shape does not change. The `evidence` sentence names the root kind ("This React Router .client module", "The client code of this React Router route module"). The `client-server-leak-no-client-roots` message now says that no framework plugin supplied a client root. No `schema_version` change.
- **Requested checks that did not run reach every output** (issue #4067): one new open-set kind, `requested-rule-off`, reports an explicit rule selection whose rule the config sets to `off`. It carries `rule` (the canonical rule name) and `flag` (the canonical CLI selector, such as `--only-rules unused-deps` or `--only-rules cycles`; a typed API or MCP request reports the same selector). There is one entry per rule. A run with no selection, a selector that turns its rule on (`--only-rules private-type-leak`, `--only-rules absent-component-prop`, `--only-rules deprecated-export-in-use`), a rule outside the selected production mode and a dependency rule in a `--file` run report nothing. It omits `degrades_analysis`, and no finding or exit code changes. JSON has the entry. SARIF `toolConfigurationNotifications[]` has `level: note` and `properties` with `setting: "rules"`, `rule` and `flag`. Markdown, `github-summary`, the PR comments and the review summary `body` add a `Requested checks that did not run` section, and the other formats print one stderr note unless `--quiet` is set. MCP adds one root `warnings` sentence, and the Action and the GitLab template print one job-log warning. `--lean` keeps the first entry of the kind and `count`, so the full list needs a run without `--lean`. The kind set is open, so `schema_version` does not move.
- **A family request that can report nothing reaches every output** (2026-12-22, issue #6716): `fallow health --complexity`, `--coverage-gaps` and `--css`, `fallow health` without a section, and `fallow security` now add one `requested-rule-off` entry when the config turns off each rule that the request can report. The entry has `flag` (`--coverage-gaps`, `fallow security`), `rule` (the family name: `complexity`, `coverage-gaps`, `css`, `health` or `security`) and the additive optional array `rules` (the codes of the disabled rules). An entry of an explicit rule selection has no `rules` array. A run with one eligible rule, a bare `fallow` run and `fallow audit` add no family entry. When `overrides` turns a security or complexity rule on for an analyzed file, the entry of that rule now goes away, because the check runs. No finding, exit code or `schema_version` changes.
- **Override rules with no effect reach every output** (issue #4065): one new open-set kind, `override-rule-ineffective`, reports an `overrides` rule that cannot change a result. It carries `rule` (the canonical plural kebab name, also when the config uses an alias), `files` (the `overrides[].files` globs as written) and `reason` (a kebab-case token). The token set is open, so a consumer must tolerate a new value. `project-level` marks a rule that reads only the top-level severity: `unused-dependencies`, `unused-dev-dependencies`, `unused-optional-dependencies`, `unlisted-dependencies`, `type-only-dependencies`, `test-only-dependencies`, `dev-dependencies-in-production`, `duplicate-exports`, `re-export-cycle` and `unused-catalog-entries`. `base-rule-off` marks a rule that is off at top level after CLI flags, with an override of `warn` or `error`, so the detector does not run. This reason covers each rule that an override cannot turn on. Before v4.0.1 it covered only 19 rules, and the other entries of this type gave no diagnostic (issue #7316). An override can turn on the security rules, the complexity rules, the audit rules and some opt-in rules; the `overrides` description in the config schema lists them. An entry has one reason. Equal `(rule, files, reason)` entries appear once, in config order. The entry has `path: "."` and no `degrades_analysis`. It changes no finding and no exit code. It uses the same envelopes as the unmatched-pattern contract above. SARIF `toolConfigurationNotifications[]` has `level: note` and `properties` with `setting: "overrides"`, `rule`, `files` and `reason`. Human, compact, CodeClimate and `github-annotations` print one stderr note per entry. Markdown, `github-summary`, the PR comments and the review summary `body` add a separate `Override rules with no effect` section. `fallow report --from` uses the same place as the live run. The LSP marks the key in `overrides[].rules` that the user wrote, and an entry that it cannot find goes to the output log. A `--production` run keeps the entries, and the dependency rules follow the dependency-report gate of the unmatched glob. Two earlier stderr warnings moved to this kind, for `duplicate-exports` and `re-export-cycle`. They printed at config load in every command, and also with `--quiet`. They now appear only in the runs that carry this route: `dead-code`, bare `fallow`, `audit` and `architecture`. `health` and `duplication` no longer print them, and `--quiet` removes the human note. No `schema_version` moves; the kind is covered by the open-set exception above.

- **Baseline source** (2026-12-04, issue #5725): `baseline_staleness` gains the additive optional string `source`. It says where the path of the loaded baseline came from: `flag` (a baseline flag), `config` (the `baselines` section) or `audit_config` (an `audit.*Baseline` key, which only `fallow audit` reads). The CLI writes it on `dead-code`, `architecture`, `duplication`, `health`, each section of the bare run and each section of `audit`. The typed API does not write it. The value set is open. No `schema_version` moves.
- **Shallow directories section** (2026-11-24): the `health` envelope gains the additive optional root object `shallow_directories` (`min_interface`, `total`, `directories[]`) and the `sections` token `shallow-directories`. Only a run with `--shallow-directories` (MCP `shallow_directories`) produces them. Each `directories[]` entry has `path`, `anchor_file`, `shown_count`, `shown_files`, `hidden_count`, `items[]` (at most 7: `name`, optional `is_default`, `path`, `line`, `kind` of `function` or `class`, `outside_files`, optional `members`), `more_items` and `actions[]` (`narrow-interface`, and `ignore-directory` with `config_key` and the escaped glob `value`). SARIF adds the rule `fallow/shallow-directory` at level `note`, and CodeClimate adds the check `fallow/shallow-directory` at severity `info`, both on the anchor file with no line. The CodeClimate fingerprint reads the directory, not the anchor file. The config gains `health.shallowDirectories` (`minInterface`, `ignore`). The SARIF fingerprint also reads the directory. The section has no score weight and no gate. The `sections` value set is open, so no `schema_version` moves. Earlier releases added the `change-coupling` and `mutation` tokens under the same open-set rule.
- **Health sections and the remaining baseline count** (2026-10-02): the `health` envelope (grouped and ungrouped, CLI and programmatic, the `health` block of the bare combined run, and the `complexity` block of `audit`) gains the additive optional root array `sections`. It names the sections that the run produced, in a fixed order: `complexity`, `vital-signs`, `score`, `file-scores`, `coverage-gaps`, `hotspots`, `targets`, `trend`, `runtime-coverage` and `css`. A section is in the array when the run computed it, also when its result is empty. `complexity` means that `findings` is the complexity list. Without it, `findings` is empty because the run did not list the functions (for example `--score` or `--hotspots`), not because no function exceeds a threshold. The value set is OPEN: a consumer must accept a token that it does not know. An envelope from an older fallow has no `sections`; read that as "not known", never as "no section". `summary.baseline_staleness` on `health` gains the additive optional integer `remaining_findings`: the number of functions above a threshold that the baseline does not accept, before `--top`. It counts functions, like `summary.functions_above_threshold`, not baseline entries. It is present on every health run that loaded a baseline, also on a run that does not list the findings. `dead-code` and `duplication` do not emit it. No `schema_version` moves. The Markdown and `github-summary` renderers read both members, and keep the earlier behavior for an envelope without them.
- **Grouped health selection, counts and trends** (2026-10-01): the grouped `health` envelope gains the additive optional root field `group_filter` (the `--group` patterns as given) and a `request_outcomes["group-filter"]` entry with `affects: "scope"` and a `scope_size` that counts the kept groups (`0` means no group matched). Each `groups[]` entry gains the required counts `severity_critical_count`, `severity_high_count`, `severity_moderate_count` (after the baseline filter, before `--top`) and `hotspot_count` (ranked hotspot entries before `--top`). `hotspot_count` is not `vital_signs.hotspot_count`: the second counts only files with a hotspot score of 50 or more and feeds the score and the trend. Each group can also carry the optional `trend` (the `health_trend` shape) and `trend_status` (`compared`, `new_group`, `no_group_baseline`; the set is open). `no_group_baseline` also applies to a group that the stored `group_filter` of the baseline run left out. The new open-set diagnostic kind `trend-group-baseline-unavailable` carries `cause` (`snapshot-has-no-groups` or `grouped-by-mismatch`) and answers `degrades_analysis: false`, because the project trend is not affected. The health snapshot file moves to `snapshot_schema_version` 11 with an additive optional `groups` object (`grouped_by`, optional `group_filter`, and per group `key`, `files_analyzed`, `vital_signs`, `counts`, optional `score` and `grade`, `severity_critical_count`, `hotspot_count`). An older binary ignores the field, and this binary reads v1 to v10 snapshots with `groups` absent. The health envelope `schema_version` does not move.

- **Degraded health inputs reach `workspace_diagnostics[]`**: seven new open-set kinds record a health input that did not load, each with the `message` and the next-step hint every kind carries, and each recorded whether or not `--quiet` was passed. `file-scores-unavailable` (scoring failed, so the score list is empty and the scored-file count is `0` because nothing was measured), `hotspots-skipped` (the hotspot, churn and ownership sections report nothing rather than zero; `cause` names which input stopped them, as `not-a-repository`, `invalid-since` or `churn-file-unreadable`, and the set is open like every other token set here. `no-commits` joined the set later for a current branch with no commit yet (issue #2803), with no `schema_version` move. Only the first shipped before the member existed, and its `message` is byte-identical to what it always was; `invalid-since` and `churn-file-unreadable` previously reached a `tracing` line and no consumer at all. The CLI, the MCP tools and the Node bindings refuse a malformed `--since` before the run, so only a Rust caller of the engine gets `invalid-since`. `cause` is a required member of that entry in the schema, the way `ownership-unavailable`'s is, so a consumer validating an envelope from an older build against a newer schema copy must follow this section's rule and validate against the schema shipped with the version it runs), `shallow-clone` (churn covers the fetched history only; `ownership_requested` says whether ownership was asked for and therefore skewed too), `unpinned-clock` (no commit timestamp, so churn recency and ownership staleness drift between runs over one commit), `ownership-unavailable` (`cause` is `invalid-bot-pattern` or `codeowners-parse-failed`), and `trend-snapshot-unreadable` (a saved snapshot the trend could not use) all answer `degrades_analysis: true`, because each is a result the run could not measure as asked. `coverage-auto-detected` answers false on purpose: nothing degraded, it is provenance, and `path` names the coverage file that fed the CRAP scores so a score computed against a file nobody chose can be reproduced. Every stderr line these replace is unchanged in wording; the auto-detected coverage note is now quiet-gated like every other health note instead of gated on `CI` being set, which printed it only where a consumer discards stderr and hid it from the human who could act on it. No consumer change is required, because the shipped integrations and the MCP tools select on `degrades_analysis` rather than on a kind allowlist. The kinds move no `schema_version` under the open-set exception for `workspace_diagnostics[].kind` documented above.

- **A config a framework plugin could not use reaches `workspace_diagnostics[]`**: two new open-set kinds record what a plugin read and could not act on, each carrying `plugin` (the plugin as it labels itself), `key` (the config key) and `reason` (a kebab-case token), with the config file in `path` like every other path-shaped diagnostic field, project-root-relative with forward slashes. No prose member: the `message` every kind carries is composed from those three. `plugin-config-unreadable` answers `degrades_analysis: true` and warns on stderr, because a declaration the user wrote did not reach the analysis: its `reason` set is `not-object-literal`, `array-form`, `spread` and `unreadable-entries`, and the Module Federation reader records it for an `exposes` or `remotes` declaration it could not read in full, naming the plugin that owns the config file (`webpack`, `rspack`, `rsbuild`, `vite`, `nextjs`) when the options were read from that plugin's own config and `module-federation` for a standalone `module-federation.config.*`. The `array-form` token reaches `remotes` only: the array form of `exposes` is read. `plugin-effect-not-modeled` answers false and warns on no channel, because nothing the run could measure was lost: its `reason` set is `key-effect-not-modeled` and `config-property-unreadable`, and the Nuxt auto-import gate records it for a `components:` or `imports:` surface that kept its convention entry patterns under `autoImports`, once per config file and surface, only where a pattern was actually retained. The same plugin also records it for a source file that reads `#components` or `#imports` in a way fallow cannot narrow to names, such as a spread of a namespace import: `path` is that file, `key` is the module (`#components` or `#imports`), `reason` is `key-effect-not-modeled`, and every name of the module counts as used. That entry is recorded after import resolution, from the resolved project that a warm graph cache restores, so a warm run carries it too. Both token sets are OPEN, the same tolerate-unknown-values contract `workspace_diagnostics[].kind` documents, and a token a consumer does not recognise means "some reason" rather than an error. One config file can hold two entries under one kind and one path (`exposes` and `remotes` both unreadable), so a consumer keyed on kind plus path must widen to the payload; the stderr dedupe and both registry folds already do. The kinds are recorded by the plugin stage, which runs in the dead-code prelude, so they reach the envelopes whose run includes a dead-code analyze pass (`dead-code` / `check` grouped and ungrouped, `health`, `flags`, `audit` under `dead_code`, the bare combined root) and not a standalone `fallow duplication`, the rule the analysis-stage kinds already follow. Plugin config parsing is not cached, so a warm cache carries them exactly like a cold run, and each run replaces the previous run's set so a fixed config drops out. `fallow project info` and the MCP `project_info` tool carry both kinds too, because they run the same plugin stage: see the next bullet. No consumer change is required: the shipped integrations and the MCP tools select on `degrades_analysis` rather than on a kind allowlist, so the GitHub Action and the GitLab template report `plugin-config-unreadable` in their existing aggregated degraded-inputs warning and set their degraded output. That job-summary note now reads "Some findings or scores were computed over less than the whole project, or from an input that did not load", matching the analyze step's own wording, because not every degrading kind is about files. Exit codes are unchanged and no `schema_version` moves, under the open-set exception for `workspace_diagnostics[].kind` documented above.
- **`fallow project info` uses the analysis entry points** (a detection accuracy correction, issue #2804): `fallow project info` and the MCP `project_info` tool ran each package's plugins on a separate path, with no workspace merge, no `autoImports` gate and no script analysis, and assembled the entry points with their own discovery, so `fallow project info --entry-points` could name files the analysis does not treat as entry points and miss ones it does. On a Nuxt project with `autoImports: true`, it listed every component and composable as an entry point, while `fallow dead-code` reported the unreferenced ones as unused files. The listing now runs the analysis plugin and script stage and the analysis entry-point discovery, so `entry_points[]` and `entry_point_count` are the set the analysis uses (deduplicated, as the analysis counts them), narrowed afterwards to a path or changed-file scope; the plugin stage always sees the whole discovery. The listing also records `plugin-config-unreadable` and `plugin-effect-not-modeled` in its `workspace_diagnostics[]`, with the same payload as the analysis envelopes. The array was present only with the workspace listing (`--workspaces` or the default all-sections run); it is now also present, with only these plugin entries, on a `--plugins` or `--entry-points` listing whose plugin stage recorded one, and absent otherwise, so a listing with no plugin problem keeps its shape. The entry-point set can move on any project where the two paths disagreed; no field changes type and no `schema_version` moves.

- **`plugin-config-unreadable` for a Playwright `testMatch`** (2026-12-11, issue #6222): the Playwright plugin translates a regular-expression `testMatch` or `testIgnore` into globs. A `testMatch` expression without a translation records a `plugin-config-unreadable` entry whose `plugin` is `playwright`, `key` is `testMatch` and `reason` is the new token `regex-not-translated`, because every script file below `testDir` stays an entry point. The `key` set and the `reason` set were already open, so no `schema_version` moves and no consumer change is required.

- **`plugin-config-unreadable` on a source file that calls the Federation runtime** (2026-09-24): the Module Federation plugin now reads `registerRemotes` and `loadRemote` calls in a file that imports them from `@module-federation/runtime` or `@module-federation/enhanced/runtime`. A call whose argument is not a static literal records a `plugin-config-unreadable` entry whose `path` is that source file, `plugin` is `module-federation`, `key` is the function name (`registerRemotes` or `loadRemote`) and `reason` is the new token `dynamic-argument`. Both the `key` set and the `reason` set were already open, so no `schema_version` moves and no consumer change is required: the GitHub Action, the GitLab template and the MCP tools select on `degrades_analysis`, and a saved envelope that carries the new values loads in `fallow report --from`. A consumer that reads `path` as a config file sees a source file for these entries.

- **Two more Federation runtime functions, and SFC script blocks** (2026-09-25): the Module Federation plugin also reads `init` and `createInstance` calls, whose options declare `remotes`, and reads the runtime calls in the `<script>` blocks of a `.vue` or `.svelte` file. A `plugin-config-unreadable` entry and a trace `sources` entry can now carry `key` `init` or `createInstance`, and `path` or `config` can name a `.vue` or `.svelte` file. A `plugin-config-unreadable` entry and a trace source can also name a helper module that a bundler config imports, where they named only a config file before. The `key` set is open, so no `schema_version` moves and no consumer change is required.

- **Trace output names the Module Federation source** (2026-09-24): the `--trace-file` JSON (`FileTrace`) and the `--trace-dependency` JSON (`DependencyTrace`) gain an optional `sources` array, with the same field on the MCP `trace_file` and `trace_dependency` tools and the programmatic trace API. Each entry is a `TraceSource` with `kind` (`module-federation`; the set is open), `plugin` (the plugin that read the config, such as `module-federation` or `webpack`), `config` (the root-relative config file) and `key` (`exposes` for an exposed file, `remotes` for a remote alias; the set is open). A remote that only a literal runtime call names has an entry whose `config` is the source file and whose `key` is `registerRemotes` or `loadRemote`. A file trace lists each config whose `exposes` makes the file an entry point. A dependency trace lists each config that declares the name as a `remotes` alias, which marks the name as a remote container rather than an npm package. The array is omitted when it is empty, so a trace with no Federation involvement is byte-identical to before. No field changes meaning, no `schema_version` moves, and no consumer change is required.

- **Dependency trace usage object** (2026-10-08): `DependencyTrace.usage` is an additive optional object with its own `schema_version` `"1"`. `fallow trace --dependency <package>` always emits it. It is absent on `fallow dead-code --trace-dependency` and on the MCP `trace_dependency` tool and `fallow_api::run_trace_dependency` without a usage parameter, so those outputs are byte-identical to before. The envelope `schema_version` does not change. The key sets of `usage.specifiers[].unresolved` and `usage.unresolved` are closed in version 1. `UsageSiteKind` (`usage.sites.items[].kind`) is open: read an unknown kind as an unresolved site. The JSON schema types `kind` as a plain string and lists the known values in its description, so a schema check accepts a new kind. `usage.sites.next_cursor` is an opaque token; a token from another package or another specifier list exits 2 (`FALLOW_TRACE_INVALID_CURSOR` on the programmatic path).

- **Two more reasons for `plugin-config-unreadable`** (2026-09-23): the `reason` set of `plugin-config-unreadable` adds `unrecognized-call` and `import-target-unreadable`. The Module Federation reader records `unrecognized-call` when the options pass through a call that is not a known config wrapper (`createModuleFederationConfig` and `defineConfig` are known). The reader reads the object literal that the call receives as a lower bound, and records the reason against each Federation key that literal declares. It records `import-target-unreadable` when it follows a relative import or `require` and cannot read the target, against each Federation key that the readable part does not declare. Each token renders its own sentence, and neither remedy asks for an object literal. The set was already open, so no `schema_version` moves and no consumer change is required: the GitHub Action, the GitLab template and the MCP tools select on `degrades_analysis`, and a saved envelope that carries a new token loads in `fallow report --from`. A consumer that matches on the old four tokens sees a token it does not recognise, which means "some reason".

- **`--group-by` says so on every format that cannot carry it**: grouping is carried by `json`, `human`, `sarif` and `codeclimate`, and the remaining formats render one flat document. That fallback is unchanged and still exits `0`: it is a less useful report rather than a wrong one, and failing a run that passes `--group-by` globally across several formats would be a breaking change out of proportion to the defect. What changes is that it is no longer silent. `compact`, `markdown` and `badge` already printed a one-line stderr note; the four CI comment and review formats plus `github-annotations` and `github-summary` printed nothing at all, and they now print the same note, which names the format the way `--format` spells it. The four comment and review bodies additionally carry one clause stating the requested mode and pointing at `--format json`, joined to the existing note rather than replacing it, and `fallow report --from` renders the identical clause from a saved grouped envelope's `grouped_by`. No envelope changes shape and no `schema_version` moves: the fallback is decided at render time, and the one format with an envelope supports grouping, so there is nothing to record on the wire.
- **`fallow report --from` renders a saved run's gate verdicts and never its exit code**: the re-render reads `gate_outcomes` off the saved envelope and states what each gate concluded. Coverage is per format: `github-summary`, `github-annotations`, `pr-comment-github`, `pr-comment-gitlab` and the two review targets carry the line; SARIF and CodeClimate do not (see below). The line is informational on every surface. It never escalates to `::error::`, because the render cannot know which gates the consumer armed through its own inputs: `audit-verdict` can fail with `enforced: false` when `findings-gate: false`, so an error-level line there would paint a red annotation on a green run. The integration owns the failing exit. On the annotations target the line is emitted FIRST, because that stream is capped by the consumer and a verdict appended after the findings is the first thing a noisy run drops. It does not change the check-run `conclusion`, which stays the deliberate non-blocker it has been, and it does not reproduce the producing run's exit code: every `fallow report` render exits 0 and the caller owns the status, which is what lets a pipeline analyze once and render many without the render steps failing. SARIF carries no gate block (there is no `invocations` section to put one in) and CodeClimate is a bare issue array by specification, so neither states a verdict. Nothing is lost in transit: the re-render holds the saved envelope untyped and preserves every root key, so a gate field added later is present on every render path, grouped envelopes included, without a change here.
- **What a run was asked to do, and whether it did it, reaches machine consumers**: `request_outcomes` is an additive optional OBJECT keyed by request name, carried at the envelope root of `dead-code` / `check` (grouped included), `duplication` (grouped and ungrouped), `health` (grouped and ungrouped), `security`, `flags`, `suppressions`, `fix`, and the bare combined envelope. On the combined envelope the ROOT is the only carrier, the same rule `workspace_diagnostics` follows there, so a run that skips a section still reports what it was asked for. `audit` carries none: it exits 2 rather than widen when its base ref will not resolve, and it states its own scope through `base_ref` and `base_description`. The object is emitted whenever the run RECEIVED at least one narrowing request and is absent otherwise, and an empty object is never emitted, so a run that asked for nothing is byte-identical to one produced before the object existed and no `schema_version` moves. Each entry carries `status` (`applied` or `not-applied`), `affects` (`scope` or `artifact`), `requested` (what was asked, as the user spelled it and never normalised, so it must not be joined to the project root the way every other path-shaped field is), and, exactly when `status` is not `applied`, `reason` (a kebab-case token) and `message` (one sentence naming the next step, byte-identical to the BODY of the stderr line for the same case: stderr prefixes `Warning: ` or `fallow: warning [diff-file]: `, and the envelope carries the sentence without the prefix). An entry may also carry `scope_size`, an additive optional non-negative integer present when the run applied the request AND measured what it left in scope, absent otherwise, including on every unapplied entry. The unit belongs to the NAME, not to the object: `diff-filter` counts added lines plus one for each touched file that adds no line (a pure rename), because its filter keeps a finding on an added line or on a whole touched file, so `0` means that the diff touches no file and adds no line, and `changed-since` counts the changed files that the run analyzed (a changed file that discovery or an ignore rule dropped does not count, so a change to a README only gives `0`, and a combined run counts a file that any of its analyses kept, since a per-analysis `production` setting can give them different files), so read the unit off the key the entry sits under and never across names. Read an absent member as "not measured", never as zero. The count is what the run INDEXED rather than the diff's true total: `diff-filter` indexes at most one million added lines and reports that cap for a larger diff, so read any non-zero value as a lower bound. `0` is the case the member exists for: the request applied over an EMPTY scope, so every source-anchored finding filtered out and the clean report that follows covered nothing. That is why the empty scope stays `status: "applied"` rather than becoming a new status: all four shipped consumers gate on `status != "applied"` before reading `affects`, so a new status would have made them tell a reader that a run with nothing to analyze had reported more of the project than was asked for. All four consumers state that case once, beside the line they already print for an unapplied request: the GitHub Action and the GitLab template warn from the envelope they captured, the MCP tools add a sentence to `warnings[]`, and the comment, review, `github-summary` and `github-annotations` bodies carry a clause on their request-outcome line. An envelope from a binary that publishes no such member makes none of them say anything. Honoured requests are published too, so an absent object means "nothing was asked for" and never "nothing failed", and a reviewer can read "this report IS scoped to the change" positively. **Read `affects` before saying what an unapplied entry means.** On `scope` it means the report that follows is complete, valid, and WIDER than what was requested; on `artifact` it means a file the run was asked to write beside the report was not written, and the report's own scope is untouched. An unwritten artifact gives exit code 2, unless the reader of a pipe closed it early. Select on `affects`, never on a name list: a request name added in a later release carries its own class, and a consumer that assumes the whole object narrows the report will tell its reader that an unwritten SARIF file widened the analysis. The class value set is OPEN like the others, and a class a consumer does not recognise must not be read as `scope`. The key set is OPEN and so is the `status` value set, the same tolerate-unknown-values contract `workspace_diagnostics[].kind` documents: a name or a status a consumer does not recognise means "some request" and "some outcome", not an error, and an unrecognised status must never be read as applied. The names this build emits are `changed-since` (reasons `git-missing`, `not-a-repository`, `git-failed`, and `invalid-ref`, which only the programmatic API can reach because the flag's own parser fails a malformed ref with exit 2), `diff-filter` (reasons `oversize`, `unreadable`, `not-utf8`, `foreign-namespace`, `ambiguous-base`) and `sarif-file` (reasons `directory-create-failed`, `write-failed`, `serialize-failed`). `sarif-file` is the one `affects: "artifact"` name today. `dead-code`, `architecture`, `security` and the bare combined run publish either outcome. After a failed write they print the complete report, and `exit_code` and the process exit code are 2. `requested` is the `--sarif-file` path, an unapplied entry means nothing was written there so a consumer uploading that path to code scanning has nothing to upload. The primary report on stdout is complete. A diff that parsed but names no analyzable file reports `applied`: the filter was applied over an empty scope, which is a different fact from a filter that stood down. Until now these facts lived on stderr only, which `--quiet` removes on the env-var diff channel entirely, so the documented CI paths (the GitHub Action, the GitLab template, and every MCP tool) could not see them at all. The Action publishes the unapplied `scope` names as its `requests-unapplied` output and warns once; the GitLab template writes the same list into `FALLOW_REQUESTS_UNAPPLIED` in `fallow-gates.env` and prints the same line. Both list narrowing requests only, so a workflow gating on either to detect an unscoped run cannot trip on a failed artifact write. `flags` and `suppressions` carry the `changed-since` entry and nothing else: the diff source is resolved once per process before the command runs, and neither applies a diff filter, so an entry for one would claim a narrowing that did not happen. Neither envelope moves its `schema_version` (`8` for `flags`, `1` for `suppressions`), because the object is absent on a run that passed no narrowing flag. The programmatic routes (the Node bindings and the MCP typed route) publish the same object on the `dead-code` (and its circular-dependency and boundary variants), `duplication`, `health`, `security`, `flags`, `fix` and bare combined envelopes, with the `diff-filter` entry for the diff the call resolved. A diff inherited from `FALLOW_DIFF_FILE` (on the MCP server, `AnalysisOptions::ambient_diff_file`) is read and placed by the same code as the CLI's, so it publishes the same label, reason token, sentence and `scope_size`, and a file that cannot be read or placed stands down to full scope instead of failing the call. Before, the MCP typed route returned `isError` with `FALLOW_INVALID_DIFF_FILE` for that case while the CLI route returned a `not-applied` outcome. A diff the caller passes itself (`diffFile`) still fails the call with `FALLOW_INVALID_DIFF_FILE` when it cannot be read, because the caller can fix its own argument, and an applied one publishes `requested` as `diffFile <path>`. The typed flags route applies the diff to the flags it reports, unlike the CLI `flags` command, so its `diff-filter` entry states a real narrowing. The programmatic routes also publish the `changed-since` entry, with the same label, reason token, sentence and `scope_size` as the CLI. A ref inherited from `FALLOW_CHANGED_SINCE` (on the MCP server, `AnalysisOptions::ambient_changed_since`) that does not resolve stands down to full scope with a `not-applied` entry instead of failing the call, as a bad `--changed-since` does on the CLI. A ref the caller passes itself (`changedSince`, or the `since` and `changed_since` tool arguments) still fails the call with `FALLOW_CHANGED_FILES_FAILED`. The `audit` and `decision_surface` tools read `FALLOW_CHANGED_SINCE` as their base ref, not as a narrowing request, so it keeps the hard error there. The `project_info`, `list_boundaries` and trace tools also keep the hard error for a ref that does not resolve, because their envelopes carry no `request_outcomes` and a ref that stood down would widen their result with nothing to say so; the trace tools do not narrow by the ref at all.
- **`fallow report --from` renders a saved run's request outcomes**: the re-render reads `request_outcomes` off the saved envelope and states what the run was asked to do, on the same formats that carry the gate line and with the same reasoning. The clause joins the existing note rather than replacing it, and the live `--format` render and the re-render produce byte-identical bodies for one envelope. It is informational and never escalates: on the annotations target it is a `::notice::`, because the Action already owns the warning for this fact and a second escalation would double-count against GitHub's ten-annotations-per-level budget. One exception to "reads it off the saved envelope": the comment and review targets state a `diff-filter` that stood down in the RE-RENDER's own process, overlaid on the saved object. Those two documents are filtered by the diff the rendering process was given, which in both shipped integrations is a diff their comment and review steps download themselves, so a stand-down there is a fact about the body being written and nothing else records it under `--quiet`. Only a stand-down is overlaid: a filter that applied claims nothing of its own, so a saved entry recording that the FINDINGS were computed at full scope survives, and a healthy render is byte-identical to what it produced before.
- **Dead-code findings can carry `reachability_caveats[]`**: twelve arrays
  (`unused_files[]`, `unused_exports[]`, `unused_types[]`,
  `unused_enum_members[]`, `unused_class_members[]`, `unused_store_members[]`,
  `unused_namespace_members[]`, `unused_protected_class_members[]`,
  `unused_frozen_object_members[]`, `unused_dependencies[]`,
  `unused_dev_dependencies[]`, `unused_optional_dependencies[]`) may carry an additive optional array of
  kebab-case tokens. It appears on the `dead-code` and `dead-code-grouped`
  envelopes, under `check` on the bare combined envelope, and under `dead_code`
  on the audit brief. It records that the verdict rests on an import graph the
  run already knows is incomplete, because some source file's imports were never
  read. Six `workspace_diagnostics[]` kinds raise it: `source-parse-degraded`,
  `source-nesting-too-deep`, `source-read-failure`, `skipped-large-file`,
  `skipped-minified-file`, and `skipped-source-dotdir`. The size skip is the one that fires at default
  settings, at 5 MB.

  Two tokens exist today: `incomplete-file-analysis`, meaning this finding's own
  file was not fully analyzed, and `incomplete-import-graph`, meaning some module
  feeding the verdict was not. Treat the set as open, the way
  `workspace_diagnostics[].kind` is open: a token this build does not recognise
  means "some caveat", not an error.

  Which findings carry which. `unused_files[]`, `unused_exports[]` and
  `unused_types[]` rest on reachability, so a degraded parse raises
  `incomplete-import-graph` on them only when the degraded module is itself
  reachable; a file the run never read raises it on all of them, because such a
  file has no graph node and its reachability cannot be observed. The member and
  dependency arrays rest on no reachability filter, so any incompletely analyzed
  file raises the token on every one of them. A dependency finding never carries
  `incomplete-file-analysis`, because the file it names is a `package.json`. No
  other issue array carries the field.

  What you must do: a caveated finding reports `auto_fixable: false` on its
  mutating action (`delete-file`, `remove-export`, `remove-enum-member`,
  `remove-class-member`, `remove-dependency`), with the reason in that action's
  `note`. Plan against `auto_fixable`, not against the presence of the action.
  Every mutation surface agrees with that flag: `fallow fix` withholds the write,
  the MCP `fix_preview` and `fix_apply` tools inherit that because they run it,
  and the LSP offers no `Remove unused export` and no `Delete this unused file`
  quick fix while a caveat stands.

  What stays the same: the finding is still reported, unfiltered, with the same
  number of actions in the same order (`actions[0].type` is unchanged) and its
  suppress alternative intact. For generic syntax errors, skipped large files,
  and hidden folders, severity and exit codes do not move. When a run degrades
  on Flow syntax (`source-parse-degraded` with `flow_syntax: true`), affected
  dead-code findings carrying `incomplete-file-analysis` or
  `incomplete-import-graph` are capped from `error` to `warn` so the default
  `error-severity-findings` gate passes; `--fail-on-findings` and `--ci` still
  promote them to `error`. The array is omitted when empty, so a run that read
  every file it discovered is byte-identical and no `schema_version` moves.
  Store members carry the caveat as disclosure only: no surface offers a
  mutation for one, so there is nothing to withhold, but every surface that
  reports one still names it.
- **Dead-code findings can carry `confidence` and `confidence_reasons[]`**:
  the `details` object of a `findings[]` row may carry these two additive
  optional fields when `rule` is `unused-file`, `unused-export` or
  `unused-type`. This applies to every envelope that has these rows.
  `confidence` is `high` or `low`. An absent `confidence` means `high`, and
  fallow omits both fields when no reason applies.

  Two reasons exist today, always in this order:

  - `generated_file`: the path or the header of the file marks it as generated
    code. This is the rule that `fallow fix` uses for
    `skip_reason: "generated_source"`.
  - `off_graph_consumer_dir`: a directory in the path below the project root has
    a name that tools often read without an import. The names are `__mocks__`,
    `__fixtures__`, `fixtures`, `e2e`, `e2e-tests`, `cypress`, `playwright`,
    `examples`, `evals` and `golden`. This is the rule that `fallow fix` uses
    for `skip_reason: "low_confidence_off_graph"`.

  The set of reasons is open. Accept a reason that you do not know as one more
  reason for a low confidence.

  What stays the same: a reason never removes, filters or reorders a finding,
  and it never changes the severity, the actions, the `finding_id` or the exit
  code. The human report and the other text formats do not show the fields. No
  `schema_version` moves. These fields are separate from
  `reachability_caveats[]`, which records that the run did not read every file.
- **`fallow fix` withholds a mutation whose finding carries a caveat**: the
  write is declined, not attempted, and the decision is keyed on the presence of
  a caveat rather than on which diagnostic produced it.

  What you must do: gate on `skip_reason: "low_confidence_incomplete_analysis"`,
  which appears on the entry alongside its own `reachability_caveats` array. Do
  not parse the reason prose. Entry shapes differ by kind. A withheld dependency
  is a `remove_dependency` entry and a withheld member a `remove_enum_member` or
  `remove_class_member` entry, each with `applied: false` and `skipped: true` and
  each naming what it would have removed. Withheld export removals are reported
  as one `type: "skipped"` entry per file, naming no export and no line. The
  counters follow that split: `skipped_low_confidence_dependencies` and
  `skipped_low_confidence_members` count withheld entries (the first also counts
  a dependency that `fix` keeps because a package script names its binary or
  because pnpm has a patch for it), while
  `skipped_low_confidence_exports` counts files, so three withheld exports across
  two files report `2`. All three counters are always present and `0` on a clean
  run.

  What stays the same: the exit code, and the finding itself, still reported by
  `fallow dead-code` for manual confirmation. A class member's removal is opened
  only by the type-aware sidecar, so a project with no semantic pass sees no
  `remove_class_member` entries at all.
- **Every surface that recommends acting on a caveated finding names it**: the
  finding ships everywhere, unfiltered, with its `actions` array intact; only the
  mutation is withheld. All surfaces resolve the same labels through one shared
  helper.

  Where the text appears:

  - `--format json`, and the grouped, combined and audit envelopes: the
    `reachability_caveats[]` array itself.
  - Export, member, file, dependency, import path, impact closure and call
    chain traces can include `reachability_caveats[]`. The optional
    `unread_sources[]` lists up to 20 project-relative paths in sorted order.
    Export, member, import path and call chain traces name unread sources
    in `reason` when a caveat applies. A dependency can have `is_used: true`
    and a caveat for a declaration in `unused_in`. Human output includes a
    `Caveat:` line. The `inspect` command combines these lines across its
    trace sections and marks affected findings in compact output.
  - human report: a dimmed ` (caveat: <labels>)` on the finding line, or, above
    the directory-rollup threshold, one section-level note counting the collapsed
    findings that carry one. `fallow check --summary` prints the same note once
    under the totals.
  - `--format sarif`: appended to the result message.
  - `--format codeclimate` and its `gitlab-codequality` alias: appended to
    `description`, which is the string GitLab renders inline on the merge-request
    diff. `pr-comment-github`, `pr-comment-gitlab`, `review-github` and
    `review-gitlab` all render from that description and inherit it.
  - `--format github-annotations`: appended to the end of the message, as a
    `Caveat: <labels>.` sentence and one line of explanation, after the
    remediation guidance.
  - `--format github-summary` and `--format markdown`: an italic
    `*(caveat: <labels>)*` inside the existing cell or finding line, so no table
    changes shape.
  - `--format compact`: a trailing `,caveat=<tokens>` field carrying the wire
    tokens rather than the prose labels, `+`-joined for more than one, appended
    after the colon-separated fields as `,fingerprint=` and `,group=` already are.
  - LSP diagnostics: the same parenthetical at the end of the message.
  - `fallow fix --format json`: `reachability_caveats` plus `skip_reason`.

  All five member arrays render it, `unused_store_members[]`,
  `unused_namespace_members[]` and `unused_protected_class_members[]` included. Store
  members reached the JSON wire first and were rendered bare everywhere else, so
  a degraded run reported a caveated enum member next to a bare store member and
  the bare one read as better evidenced. A store-member finding on a degraded run
  now carries the same text as the enum and class members beside it on the human
  report and its `--summary` note, SARIF, CodeClimate (and the four PR-comment and
  review formats that render from its `description`), markdown, compact,
  `github-summary`, `github-annotations`, and LSP diagnostics. Class-member
  `github-annotations` gained it in the same pass. No envelope changes shape and
  no `schema_version` moves; a run that read every file it discovered is
  byte-identical.

  What you must do: `review-github` and `review-gitlab` withhold the
  ```` ```suggestion ```` block on a caveated finding wherever they would
  otherwise have rendered one, and print `No one-click fix offered` in its place,
  pointing at `workspace_diagnostics[]`. Automation that applies review
  suggestions therefore has nothing to apply on such a finding. Both the block
  and its replacement need the finding's source line, which these renderers read
  under `FALLOW_ROOT` (default: the working directory), so a run that passes
  `--root` without setting `FALLOW_ROOT` renders neither.

  What stays the same: `--format badge` carries no per-finding content (and
  `fallow check` refuses the format outright), and the `health`, `duplication` and
  `security` envelopes contain no reachability verdicts. SARIF
  `partialFingerprints` and CodeClimate `fingerprint` are computed from rule id
  and location, never from the message, so a finding that gains or loses a caveat
  keeps its identity and no resolved review thread reopens. Every string above is
  absent on a run that read every file it discovered.
- **Workspace-listing diagnostic paths**: `workspace_diagnostics[].path` on the `list-workspaces` envelope (`fallow project workspaces --format json`, `fallow project workspaces --format json`, `fallow project info --format json`, and the MCP `project_info` tool) is now project-root-relative with forward slashes, matching the `workspaces[].path` field beside it. It previously emitted the absolute filesystem path, the one place in any fallow JSON envelope that did. The field's type is unchanged, so no `schema_version` moves; a consumer that treated this one path as absolute must join it onto the project root. A path outside the project root stays absolute.
- **Tagged root envelopes** are required when a `FallowOutput` report has
  a JSON object at its root. The root has a top-level `kind` discriminator. Use
  `kind` to identify the report. The schema in `docs/output-schema.json`
  defines the supported values. A test compares this list with the schema.
  <!-- fallow-output-kind-list:start -->
  `fix`, `audit`, `explain`, `inspect-target`, `trace`, `trace-error`, `review-envelope`, `review-reconcile`, `coverage-setup`, `coverage-analyze`, `project-info`, `list-boundaries`, `list-workspaces`, `health`, `duplication`, `dead-code-grouped`, `architecture-grouped`, `impact`, `impact-cross-repo`, `security`, `security-survivors`, `security-blind-spots`, `dead-code`, `architecture`, `combined`, `feature-flags`, `audit-brief`, `decision-surface`, `review-walkthrough-guide`, `review-walkthrough-validation`, `suppression-inventory`, `doctor`, `type-aware-status`, `similar-code`, `similar-code-inspect`, `similar-code-review`, `similar-code-status`, `similar-code-cache-clear`, `mutation`, `mutation-plan`, `mutation-inspect`, `mutation-tasks`, `mutation-claims`, `mutation-laws`, `mutation-verify-tests`, `agent-install`, `agent-uninstall`, `agent-status`, `hooks-status`, `hooks-install`, `hooks-uninstall`, `recommendation`, `cache-status`, `audit-cache-remove`, `audit-cache-prune`, `baselines-prune`, `plugin-check`, `rule-pack-init`, `rule-pack-list`, `rule-pack-test`, `resolved-run`, `guard`, `migrate-v4`, `license-status`, `license-activate`, `license-refresh`, `license-deactivate`, `cloud-login`, `cloud-logout`, `telemetry-status`, `telemetry-enable`, `telemetry-disable`, `telemetry-inspect`, `telemetry-inspect-example`, `feedback`
  <!-- fallow-output-kind-list:end -->
  A saved v3 baseline file can also carry a top-level `kind` (a v4 file does not), and it is NOT one of these root kinds: a baseline is not a report, its token set is the three commands that save one, and its contract is the separate bullet under **CLI interface** below.
  The `fix` report covers a preview and the result of an approved plan.
  `CodeClimateOutput` has a separate root branch because GitLab Code Quality
  requires an array. Check the root type to identify it.

  `fallow project info` returns `kind: "project-info"`.
  Run `fallow project boundaries` separately for `kind: "list-boundaries"`.

  The setup, config, license, cloud, telemetry and feedback reports have the same root branches.
  The rules for additive changes apply to them.
  `hooks-status` has no `schema_version`, `protocol_version` or `type_aware`.

  `docs/output-schema.json` does not describe the documents in this list.
  Each one has no `kind`. A test compares this list with the commands.
  <!-- fallow-output-outside-schema:start -->
  - `fallow config show` prints the config. The config schema defines it.
    With `--resolved`, the command prints the `resolved-run` report.
  - `fallow migrate --dry-run` prints the config file that the migration writes.
  - `fallow schema` and `fallow schema --cli-reference` print the capability manifest and the command reference.
    Each one has its own version field.
  - `fallow schema config`, `fallow schema plugin` and `fallow schema rule-pack` print a JSON Schema.
    `fallow schema rules` prints the rule registry.
  - `fallow ci plan-pr-comment`, `fallow ci post-pr-comment`, `fallow ci post-review` and
    `fallow ci post-check-run` print the step results that the GitHub Action and the GitLab template read.
  - `fallow coverage review-packet`, `fallow coverage deployment-changes`, `fallow coverage test-cost-report`, and `fallow coverage upload-test-intelligence` print the answer or dry-run payload of the Fallow Cloud API.
    The cloud API defines its fields.
  <!-- fallow-output-outside-schema:end -->
  SARIF follows the SARIF 2.1.0 schema.
  `docs/telemetry.md` defines the telemetry event.
  Baseline files and config files are not reports.
- **Security rule severities in `config.rules` are top-level values**: in the `security` envelope, `config.rules.security_client_server_leak` and `config.rules.security_sink` report the `configured` and `effective` severity of the top-level `rules` only. A matching `overrides[].rules` entry can set another severity for a path. An `off` override drops the candidates in that path. An `error` override makes the run exit 1 when a candidate in that path stays, also when `effective` is `warn`. The fields keep their shape and meaning, so `schema_version` does not change.
- **Security survivor schema**: `security-survivors` uses schema version `2`; `summary.unverdicted` is required and reports candidates without matching verifier verdicts.
- **Duplication stats under `--top`**: the `duplication` envelope moves to schema version `10` and the programmatic duplication envelope to `4`. `stats.clone_groups` and `stats.clone_instances` now describe the corpus the run measured, exactly like `stats.files_with_clones` and `stats.duplication_percentage` beside them. Before, `--top N` truncated `clone_groups[]` and then rewrote those two counters from the truncated array while the other two stayed corpus-wide, so one object reported two different scopes: on a sample project `9`/`19`/`12`/`4.7268` became `2`/`4`/`12`/`4.7268`. Two required integers replace what the rewrite used to encode: `clone_groups_shown` is the length of `clone_groups[]` and `clone_groups_omitted` is what a presentation cap withheld, so `clone_groups_shown + clone_groups_omitted == stats.clone_groups` always holds and is `0` on an untruncated run. Scope filters (`--changed-since`, `--workspace`, a duplication baseline) still recompute `stats` against the narrowed corpus and therefore omit nothing. A consumer that read `stats.clone_groups` as "how many groups are in this array" reads `clone_groups_shown` instead. `fallow dead-code --format json` is deliberately unchanged: `--top` stays human-output-only there, because that envelope drives exit codes and CI baselines and a consumer can slice a JSON array itself. The family axis carried the identical defect and is fixed in the same version, so no `schema_version` moves again: `--top` rebuilds `clone_families[]` from the groups that survive the cap, and on a sample project the array fell from `163` families to `3` with nothing on the envelope recording the drop, no corpus-wide family counter to compare it against, and a human notice that named the group axis only. A new required integer `stats.clone_families` counts the families the scoped corpus holds after filtering, and two new required integers `clone_families_shown` and `clone_families_omitted` split it exactly as the group pair does, so `clone_families_shown + clone_families_omitted == stats.clone_families` always holds and is `0` on an untruncated run. `stats.clone_families` is present on every duplication `stats` object, including each `--group-by` bucket, where it counts the families overlapping that bucket. Human output moves with the wire: the default report's `Duplication (N clone groups)` header and its withheld-groups footer now name the measured corpus instead of the capped listing (under `--top 3` that project printed `3` as the project total and dropped the footer entirely), the footer additionally names the families a cap withheld, and the `--summary` block's withheld-notice covers both axes and states both corpus totals. The footer reads `... N of M clone groups withheld by a display limit` and `... N of M clone families withheld by --top`: the two axes are narrowed by different mechanisms, so neither line claims the other's limit, and the wording holds at `--top 0`, where nothing was listed. Both human clean states test the measured corpus rather than the length of `clone_groups[]`, so `--top 0` no longer prints `No code duplication found` (or, under `--summary`, `No duplication found`) over a run whose `stats.clone_groups` is non-zero. Markdown output moves with them: `## Fallow: N clone groups found (P% duplication)` counted the listing while the rate beside it described the corpus, so the heading now counts the corpus and an italic line below it names how many groups and families a display limit withheld.
- **`duplication --top` and `--group-by` are refused together**: `fallow duplication --top N --group-by <mode>` used to be accepted, silently drop `--top`, and exit 0 reporting every clone group with `clone_groups_omitted` at `0`, which reads as a run that withheld nothing rather than a flag that was ignored. It now exits `2`, the repository's invalid-input code, with a message naming why: a `--group-by` bucket reports `stats` computed over every clone group in that bucket, so a global top-N truncation would leave those per-bucket numbers describing groups the output no longer lists, the exact two-scopes-in-one-object defect the `clone_groups_shown` / `clone_groups_omitted` pair was introduced to remove. Either flag on its own is unchanged, no envelope changes shape, and no `schema_version` moves. A caller that passed both should drop one; to rank inside a bucket, run `--group-by` and sort `groups[].clone_groups[]` client-side. Combined mode and `fallow audit` never set `--top` on their duplication sub-run, so they are unaffected.

- **Feature-flag envelope carries `workspace_diagnostics[]`**: `fallow flags --format json` gained the same optional array the `dead-code`, `duplication`, `health`, and `security` envelopes carry, with project-root-relative paths and `#[serde(skip_serializing_if)]`, so a run that records no diagnostic is byte-identical and `schema_version` stays at `8` under the additive-optional-field rule above. It was the one analysis command whose envelope had no key for them: a measured run on a project with an oversized file, an unparseable file, and no installed dependency tree reported `skipped-large-file`, `source-parse-degraded`, and `node-modules-missing` on `fallow dead-code --format json` and nothing at all on `fallow flags --format json`, while stderr carried only the parse warning. Each of those is a reason a flag is absent from `feature_flags[]`. The analysis-stage kinds `malformed-pnpm-workspace-yaml` and `bun-lockb-override-resolution-skipped` appear on this envelope too, because the flag scan correlates findings with dead exports and therefore runs the dead-code analyze pass that records them. That pass also records `boundaries-not-configured` and `rule-packs-not-configured`, but `fallow flags` runs no boundary or policy check, so this envelope omits those two kinds (see the entry under **Notable behavior changes within v3**). Consumers pinning the exact key set of this envelope should widen it by one. The remaining envelopes with no such key are `similar-code`, `impact`, `inspect-target`, `suppression-inventory`, and the `trace` family; they are unchanged here.
- **Feature-flag envelope carries an optional `retirement` object** (2026-09-25): `fallow flags --retirement --format json` adds a top-level `retirement` object with one row per flag, the reasons the flag can be retired, and its age from git. Without `--retirement` the key is omitted, the envelope is byte-identical, and `schema_version` stays at `8` under the additive-optional-field rule above. The per-site `feature_flags[]` array is the same with and without the option. `retirement.flags[].reasons` and the `summary.by_reason` keys are an open set of kebab-case codes; a consumer must ignore a code it does not know. Every `retirement.flags[].actions[]` entry has `auto_fixable: false`. Two new open-set `workspace_diagnostics[].kind` values record why a flag age is missing: `flag-age-shallow-clone` and `flag-age-unavailable` (with `cause` `not-a-repository` or `no-commits`, an open set). Both answer `degrades_analysis: true` and appear only with `--retirement` and a `--flag-age` mode other than `off`. `--flag-state` adds `retirement.vendor_state` and a per-row `vendor` object, and rows of the new open-set kind `vendor_export`; a consumer must ignore a kind it does not know. The gates add `retirement.regression` and `retirement.max_flag_age` only when they run. Both carry a `status` of `pass`, `exceeded` or `skipped`; a `skipped` gate never sets exit code 1. `retirement.max_flag_age` is `skipped` when no flag age was measured (a shallow clone, no repository, or the API with `flag_age` off), and its `unmeasured` count gives the flags in scope without an age. `retirement.summary.distinct_flags` counts the flags in the code only, not the `vendor_export` rows. The regression baseline file gains an optional `flags` section; `REGRESSION_SCHEMA_VERSION` stays at `2` because older builds ignore it. The regression options keep their no-op behavior on `fallow flags` without `--retirement`, so no existing pipeline changes its exit code. SARIF adds the rule id `fallow/flag-retirement-candidate` (level `note`), CodeClimate adds the check name `fallow/flag-retirement` (severity `info`), and compact adds the `flag-retire:` prefix; each appears only with `--retirement`.

- **Clone instances carry an optional `is_symlink`**: `clone_groups[].instances[].is_symlink` (and the same field inside `clone_families[].groups[]` and under `--group-by`) is `true` when the instance path is a symlink, or lies under a symlinked directory, inside the project root. The field is omitted when `false`, so a project without symlinks gets a byte-identical envelope and no `schema_version` moves under the additive-optional-field rule above. `duplication.ignoreSymlinks` (or `fallow duplication --ignore-symlinks`) removes these instances from the report instead. It also removes the symlinked files from the corpus, so `stats` (and the `threshold` gate) count only real files.
- **Duplication fragments are suppressible**: `clone_groups[].instances[].fragment` (and the same field inside `clone_families[].groups[]` and under `--group-by`) is omitted when the caller asks for a location-only payload: `fallow duplication --no-fragments`, or the MCP `find_duplication` tool, whose new `include_fragments` parameter defaults to false. The CLI keeps emitting the text by default, so the unchanged path is byte-identical. The field is now additive-optional rather than required. Each instance still carries `file`, `start_line`, `end_line`, `start_col`, and `end_col`, which address the same code. Fingerprints, `suggested_name`, refactoring suggestions, and `actions[]` are all computed before serialization, so suppressing the text changes no other value. Because the field moves from required to optional on the shared `CloneInstance` shape, every envelope that embeds it bumps with it: the `audit` envelope moves to `11`, the bare combined envelope to `12`, and the duplication envelope itself, whose bump to CLI `10` and programmatic `4` is recorded in the duplication-stats entry above rather than twice. Neither of those paths can suppress the text today, so their wire stays byte-identical; the bump records that the contract no longer guarantees the key, and a consumer pinning the exact instance key set should widen it.
- **Error envelope carries `code` and `help`**: the `--format json` error document (`{"error": true, ...}`) may now carry an additive optional `code` (a stable machine-readable identifier such as `unknown_rule`) and `help` (a remediation hint) beside `message` and `exit_code`. Both are omitted when the failure has neither, so the unchanged path is byte-identical and no envelope version moves. Commands whose failure already had a structured code (`fallow explain` on an unknown rule, the `fallow similar-code` subcommands) stop flattening the three fields into one message string. Human output appends the hint on its own `hint:` line.
- **Unknown selectors suggest the nearest token**: `fallow explain <token>`, the Code Mode `fallow.run(tool, ...)` host call, the MCP `analyze` tool's `rules` entries, an unknown `fallow://` resource URI, `fallow config rule-pack init --template <name>`, and every Node-API string option with a fixed literal set (`mode`, `sort`, `ownershipEmails`, `effort`, `typeAware.require`) answer an unrecognized name with the registered token one or two edits away instead of a fixed example list. The suggestion uses the same bounded, deterministic matcher as config rule-name typo detection and stays silent when nothing is close, so a novel token keeps the previous message. Each message keeps its existing prefix and its full list of accepted values; the suggestion is inserted, not substituted. A second, structural matcher now answers the miss edit distance cannot reach: a caller who spells out a name fallow abbreviates. `unused-dependencies` is seven edits from `unused-deps` and used to answer with a bare dump of the whole vocabulary; it now names `unused-deps`. It aligns the candidate's words against the caller's, so a longer name that merely shares a prefix (`unused-dependency-overrides`) does not win, and a token with no shared word stays unanswered. The MCP `analyze` refusal also gained the typed fields every other fallow refusal carries: `code: "unknown_rule"` (the same code `fallow explain` uses), a `help`, and `context: "analyze.only_rules"`, so an agent branches on the code instead of matching prose. Exit codes are unchanged.
- **MCP `inspect_similar_code` snapshot is an open object**: the `snapshot` parameter's input schema no longer inlines the candidate-snapshot shape, which was the single largest input schema in `tools/list`. The shape is published once as the new `fallow://schema/similar-code-snapshot` resource, and the typed check moved into the handler: a snapshot that is not a candidate snapshot is refused with `FALLOW_MCP_INVALID_CANDIDATE_SNAPSHOT`, `exit_code: 2`, and a `help` pointing at that resource, rather than a raw parser message. The parameter keeps its `"type": "object"` constraint: without it the published schema accepted a string or a number and only the server said no, so a client-side validator could not refuse what the handler would. A caller passing the snapshot back unchanged, as documented, sees no difference.
- **MCP output-limit refusal carries its measurement**: a subprocess response over the byte cap used to return a contentless tool error. It stays a tool error, with `isError`, `error: true`, and `exit_code: 2` intact, and the body now also carries `ok: false`, `truncated: true`, `result_bytes` (what the stream actually produced), `result_preview` (its first bytes), `limit_bytes`, `stream`, and `context: "subprocess"`, beside the existing `code: FALLOW_MCP_SUBPROCESS_OUTPUT_LIMIT`. The measurement field names match the Code Mode result refusal so an agent parses one shape on both surfaces, and both surfaces answer `isError` the same way for the same class of refusal: an agent gating on `isError` cannot read a 256-byte preview as a completed analysis. The `help` no longer suggests raising `max_output_bytes`, which is impossible: the parameter only LOWERS the 16 MiB default. Subprocess-backed MCP tools accept that optional `max_output_bytes` per call; the 16 MiB default is unchanged.
- **MCP resources gained two entries**: `fallow://schema/similar-code-snapshot` (static) and the `fallow://tools/{name}` template, which carries the per-flag detail (payload shapes, unit vocabularies, suppression placements) moved out of a tool's `tools/list` description. `fallow://tools` stays the terse one-line-per-tool catalogue. The `check_health` wire description is the first to be split this way; its content is preserved, relocated, and reachable at `fallow://tools/check_health`.
- **MCP guide and trace refusals are distinguishable**: `fallow://tools/{name}` used to answer a misspelled name and a registered tool that simply has no guide with byte-identical bodies. A registered tool now returns `code: "no_tool_guide"` with `registered_tool: true`, and a name that is not a fallow MCP tool returns `code: "unknown_tool"` with `registered_tool: false`; both keep `nearest_matches`, `documented_tools`, and `index`. A caller that matched on `no_tool_guide` for any missing guide should widen to either code, or read `registered_tool`. Separately, the MCP `trace_error` tool stopped pre-validating an empty `trace` itself, so that refusal is the API's typed one: `code: "FALLOW_INVALID_TRACE_OPTIONS"`, a `help`, and `context: "trace_error"`, matching the oversized-trace refusal beside it. The message and `exit_code: 2` are unchanged.
- **MCP shared parameter descriptions are one sentence**: the six parameters nearly every tool carries (`root`, `config`, `allow_remote_extends`, `workspace`, `no_cache`, `threads`) describe themselves in one sentence, worded identically on every tool that takes them, including the `symbol_impact` schema mirror that had drifted to its own phrasing. Two facts the trim removed are back, because each one bounded behavior the shortened sentence left undiscoverable: `allow_remote_extends` states again that it defaults to false and never grants process-global trust, the only statement bounding a trust-boundary flag, and `workspace` names the repo-relative path again, because patterns still match against both the package name and that path and the unmatched-pattern refusal lists only names. Only the `description` prose changed: no parameter was added, removed, renamed, retyped, or given a different default, no `schema_version` moves, and no request that was accepted before is refused now.
- **MCP `max_output_bytes` describes the refusal it actually performs**: on the twenty-two subprocess-backed tools that take it, the parameter's schema description said a response over the cap came back as `truncated` plus a preview. The behavior is and was a refusal: `isError`, `error: true`, `exit_code: 2`, and no analysis, which is what the output-limit entry above already records. An agent that lowered the cap to bound its context planned on a bounded result and got a full run that returned nothing. The description now says the call is REFUSED and names `isError` and `exit_code: 2`. The Code Mode `code_execute` parameter of the same name is a different cap on host-call output and keeps its own wording. Only the `description` prose changed: no parameter was added, removed, renamed, retyped, or given a different default, no behavior changed, no `schema_version` moves, and every request accepted before is accepted now.
- **MCP tools that write a file no longer declare a read-only hint**: `analyze`, `check_changed`, `find_duplication` and `check_health` write a baseline, regression baseline or snapshot file when the caller passes `save_baseline`, `save_regression_baseline` or `save_snapshot`. Their `tools/list` annotations change from `readOnlyHint: true` to `readOnlyHint: false` with an explicit `destructiveHint: false`, because MCP defaults `destructiveHint` to true when `readOnlyHint` is false. The `read_only` member of the matching `fallow schema` `mcp_tools` rows and the `fallow://tools` resource rows changes from `true` to `false`. Every parameter stays. A host that approves read-only tools with no prompt now asks for approval on these four tools. `code_execute` stays read-only: a host call inside it that passes one of the three write parameters is refused before dispatch with `error_kind: "invalid_params"` and a message that names the standalone tool. The refusal spends no `max_host_calls` slot. An empty `save_baseline` or `save_regression_baseline` is not refused, because it writes nothing. Before, the call wrote the file. The `save_regression_baseline` description no longer says that an absent value writes to the fallow config, because the MCP tools never passed an absent or empty value to the CLI.
- **MCP large-result tools declare a result size**: eighteen `tools/list` entries (the tools whose result passed 50,000 characters on large public projects) carry an additive `_meta` object with `"anthropic/maxResultSizeChars": 200000`. Claude Code keeps a result up to that size in the conversation instead of saving it to a file. The key is namespaced, `_meta` is an optional MCP field, and no result, input schema or annotation changes. No tool declares `anthropic/alwaysLoad`, `outputSchema` or `structuredContent`; `docs/reference/mcp-internals.md` records why.
- **MCP tool rows carry `modifies_source`**: each `fallow schema` `mcp_tools` row and each `fallow://tools` resource row has an additive boolean `modifies_source`. It is `true` only for a tool that edits source files (`fix_apply`). It is `false` for `analyze`, `check_changed`, `find_duplication` and `check_health`, which have `read_only: false` because they write a report or baseline file on request. `read_only` and the MCP `readOnlyHint` annotation do not change. A drift test binds `modifies_source` to the live `destructiveHint` annotation.
- **`github-summary` lists dead-code rows in one order for the live and the saved render**: each dead-code section of the job summary sorts its rows by path (the source file of a boundary violation, the first file of a cycle), then line, then the serialized item. A saved `--group-by` envelope listed its rows group by group under `fallow report --from`, while the live render listed them in flat path order. Both renders now show the flat order. An ungrouped run keeps its row order where the envelope already sorts by path and line. Rows with no path (duplicate exports, unlisted dependencies) sort by name. `github-summary` and `github-annotations` are now in the saved-render byte-parity suite; the suite masks only the elapsed-time token in the summary header, because two processes never share one value.
- **The combined pull-request comment carries the status note**: the comment body of bare `fallow --format pr-comment-github` and `pr-comment-gitlab` now carries the same status note as `fallow report --from` on the saved envelope: the type-aware clause, the baseline advisory, the gate inventory and the request outcomes, in that order, as one blockquote line under the callout. The Check Run summary in the decision sidecar carries the same note. A run with nothing to state renders the body as before.


#### Cyclomatic metric populations

Health vital signs include optional `cyclomatic_population` metadata alongside
`avg_cyclomatic`, `p90_cyclomatic`, and `critical_complexity_pct`. Its `functions`,
`modules`, and `templates` groups each carry a unit `count`, cyclomatic `sum`, and
nullable `max`. Sum the groups' sums and divide by their counts to reconstruct
the mean before rounding. The percentile and critical share use that same
population. Module-scope units contribute to aggregates without creating
function findings. Existing threshold, suppression, and baseline behavior is
unchanged. Older snapshots omit the metadata, indicating unknown population
rather than zero units. No metric formula or envelope version changes.

#### Report ordering and colliding duplication handles

Health complexity findings retain the requested descending metric priority.
Ties use ascending project-relative path, line, column, then function name, so
discovery order and checkout location do not change which tied finding `--top`
selects.

Each group uses the full `dup:<16hex>` handle. To replace an eight-digit
suppression, remove it and run `fallow duplication --format json`. Review the group
before you save its full key. Regenerate duplication baselines with
`--save-baseline` to record the detection settings. Groups that share the
full content hash use report-scoped
`dup:<16hex>-rN` handles. Their ordinal is assigned from canonical fragment,
location and metric ordering, independent of the checkout's common path prefix.
Changing the collision bucket can still change its report-scoped ordinals.

Groups can share the full content hash and differ in syntax that the hash does
not contain, such as `?.`, `!` or JSX text. Such a group uses the handle
`dup:<16hex>-d<8hex>`. The suffix is a hash of that syntax, so a change of the
group order does not alter it. If two groups still have the same handle, each
also gets `-rN`. A key without the suffix does not match these groups.
A single group has no suffix. A key without a suffix thus matches each group
with that hash and that instance count, also after an edit of only this syntax.
For example, `ignoredClones` has the key of two copies of `a.b`. One copy
becomes `a?.b`, and a new copy has `a?.b` too. The two copies of `a?.b` are now
a group with the same key, so the entry hides them. After such an edit, remove
the entry, review the group and write its key again.

Version 4 rejects numeric collision handles (`dup:<16hex>-N`). Run
`fallow duplication --format json` and review the current group. Use its fingerprint
for tracing and refresh its `ignoredClones` key or baseline.
Update all analyzer installations before
storing `-d<8hex>` or `-rN` suppression keys, because older versions reject that config syntax.
Use `minimumVersion` to pin a shared config's required released version.

The report field types and envelope versions are unchanged. This corrects
location-dependent ordering and introduces a distinguishable collision handle
to prevent unsafe reuse of the previous ordinal assignment.

#### Pinning the output JSON Schema

The committed `docs/output-schema.json` carries a stable top-level `$id`:

```
https://raw.githubusercontent.com/fallow-rs/fallow/main/docs/output-schema.json
```

To pin a specific revision, replace `main` with a release tag (for example `v2.75.0`) or a commit SHA in your own vendored copy of the URL. Pinning to a tag is stable across rebases; pinning to `main` tracks the latest committed schema.

ajv and other JSON Schema validators do NOT fetch `$id` over the network by default. The URL functions as a deduplication key when registering multiple schemas in one process (`ajv.addSchema` keys by `$id` when present) and as a base URI for `$ref` resolution. Vendoring the schema body into your own toolchain is supported; you may rewrite `$id` to your own scope if your pipeline registers multiple revisions in parallel.

Minimal ajv strict setup:

```ts
import Ajv from "ajv";
import schema from "./docs/output-schema.json"; // or your pinned copy

const ajv = new Ajv({ strict: true, allErrors: true });
const validate = ajv.compile(schema);

if (!validate(fallowOutput)) {
  console.error(validate.errors);
  process.exit(1);
}
```

For TypeScript types generated from the schema, see `npm/fallow/types/output-contract.d.ts` (mirrored to `editors/vscode/src/generated/output-contract.d.ts`). The npm package also exposes `fallow/capabilities.json`, a version-matched copy of `fallow schema` with CLI capability metadata, and `fallow/rule-registry.json`, the rule catalog printed by `fallow schema rules`. Regenerate the full bundle with `npm run generate:contracts`.

Use the TypeScript version type for the envelope, such as `CheckSchemaVersion`,
`HealthSchemaVersion` or `CombinedSchemaVersion`. Version 4 removes the generic
`SchemaVersion` alias and the bare finding aliases. Import the generated finding
type, for example `UnusedExportFinding`.

### CLI interface

See the [v3 to v4 command table](#cli-command-paths-in-v4-2026-12-16)
for replacements. Hotspots, change coupling and change dispersion use
12 months of history by default. Set workspace patterns in `workspaces.patterns`.

- **Top-level commands**. Use `dead-code`, `architecture`, `duplication`,
  `health`, `flags`, `audit`, `security`, `similar-code`, `mutation`, `guard`,
  `explain`, `fix`, `watch`, `doctor`, `init`, `migrate`, `inspect`, `trace`,
  `viz`, `report`, `schema`, `setup`, `config` and `project`.
  The CLI also offers `coverage`, `license`, `ci`, `cloud`, `feedback` and `telemetry`.
  `crates/types/src/command_surfaces.rs` lists analysis commands and their JSON kinds.
- **Command groups**. `setup` contains `hooks`, `agent`, `ci-template`,
  `recommend` and `type-aware`. `config` contains `show`, `plugins`, `rule-pack`,
  `baselines` and `cache`. `project` contains `info`, `boundaries`, `workspaces`,
  `suppressions` and `impact`. Use `audit --decisions` for the decision report.
- **Default behavior**. Bare `fallow` runs dead code, architecture, duplication and health.
  The combined JSON report has `dead_code`, `architecture`, `duplication` and `health` sections.
  Run `fallow security` separately. The `client-server-leak` rule defaults to `warn`.
  Neither bare `fallow` nor `fallow audit` includes security findings.
- **Coverage**. The subcommands are `setup`, `analyze`, `upload-source-maps`,
  `upload-inventory`, `upload-static-findings`, `upload-test-intelligence`,
  `review-packet`, `deployment-changes` and `test-cost-report`.
  Use `--runtime-coverage <path>` with `analyze` for local data.
  Select cloud data with `--cloud`, `--runtime-coverage-cloud` or `FALLOW_RUNTIME_COVERAGE_SOURCE=cloud`.
  `FALLOW_API_KEY` alone does not select cloud data.
- **License**. The subcommands are `activate`, `status`, `refresh` and `deactivate`.
  Use `license activate --trial` for a trial. Fallow verifies the JWT offline.
  Only `activate` and `refresh` use the network.
- **Exit codes**. Read `exit_codes` in the output of `fallow schema`.
  - 0 means no enforced gate failed. An enforced analysis gate failure returns 1.
    Invalid input, execution errors and incomplete required comparisons return 2.
    A missing resource returns 3. For example, `fallow config show --path` found
    no config, or a license was missing or invalid.
    `fallow ci` also returns 3 when GitHub or GitLab refuses the token.
    `fallow license refresh` returns 3 when Fallow Cloud refuses the credential.
  - Runtime coverage returns 4 for an unavailable, unverified or incompatible sidecar or an unexpected exit.
    Input preparation or parse errors return 5. Internal sidecar errors return 6.
    Network and cloud request failures return 7.
  - `coverage upload-inventory`, `coverage upload-static-findings` and `coverage upload-test-intelligence` return
    10 for invalid input or project state, 11 for oversized data and 12 for authentication or authorization failures.
    They return 13 for a server error (5xx), timeout (408), rate limit (429) or unreadable response.
    `coverage upload-source-maps` keeps the general meanings of 1, 2 and 7.
  - `fallow audit` defaults to `--gate new-only`. Inherited errors in changed
    files can appear in the report with exit code 0.
    Use `--gate all` to include inherited findings in the verdict.
  - `fallow security --gate new` returns 8 for a candidate on a changed line.
    `fallow security --gate newly-reachable` returns 8 for a candidate that an entry point can now reach.
    A missing required diff or base tree returns 2.
    GitLab jobs can use `allow_failure: exit_codes: [8]`.
    The GitHub Action uses `security-gate` and the GitLab template uses `FALLOW_SECURITY_GATE`.
- **Global flags**: `--report-only`, `--format`, `--config`, `--workspace`, `--production`, `--no-production` (force production mode off, overriding a project config's `production: true`; conflicts with `--production`), `--no-type-aware` (force a syntactic run even when the config or `FALLOW_TYPE_AWARE` enables type-aware analysis; conflicts with `--type-aware`), `--no-package-baselines` (ignore `workspaces.changedSince` for this run, so every workspace package is in full scope; `security` and `doctor` reject it), `--baseline`, `--save-baseline`, `--baseline-mode` (health baseline matching: `count` per file and category, the default, or `identity` per function identity for strict regression gates; an identity comparison requires a baseline saved with `--baseline-mode identity`; a save that omits the flag refuses to overwrite a baseline carrying identity buckets, and an explicit `--baseline-mode count` downgrades it on purpose), `--no-cache`, `--threads`, `--changed-since` (alias: `--base`; on `project info --entry-weight` it adds `entry_weight.base_comparison`, which compares the eager closure of each runtime entry with the ref; `project info --affected-tests` requires it and selects the tests for the files changed since the ref; `project info` without one of these two flags ignores it with a warning), `--performance`, `--explain`, `--lean` (the opt-in lean JSON profile, see the JSON output schema section; requires JSON output), `--full-tables` (with `--lean`, keep every health table row), `--ci`, `--fail-on-findings`, `--no-findings-gate`, `--sarif-file`, `--output-file` (alias: `-o`; write the report to a file instead of stdout, for any `--format`), `--fail-on-regression`, `--fail-on-stale-baseline` (exit 1 when a loaded `--baseline` has entries matching nothing this run; stricter than the advisory staleness warning, applies in every `--format` including the bare combined run, inert without a baseline, on scope-narrowed runs including production mode, under `health --report-only`, and on `fallow audit`, which only ever analyzes changed files; an inert run says so on stderr rather than passing quietly, and the exit code and stderr line are the only things the flag changes: report envelopes are byte-identical with and without it), `--fail-on-baseline-growth` (exit 1 when a loaded baseline has a key that the same file at the base ref does not have, which makes a committed baseline shrink-only; it lists each new key on stderr and publishes `gate_outcomes["baseline-growth"]` with `observed` set to the number of new keys and `threshold` set to 0; a baseline that the base ref does not have passes with a note; a base ref that git cannot resolve exits 2; it applies to `dead-code`, `duplication`, `health`, the bare run and the three `fallow audit` baselines; `health --report-only` and the review brief stand down with a note; a command that loads no baseline rejects it), `--baseline-base <ref>` (the base ref of `--fail-on-baseline-growth`; the default is the `fallow audit` base resolution; needs `--fail-on-baseline-growth`), `--tolerance`, `--regression-baseline`, `--save-regression-baseline` (the regression flags work with bare `fallow` when the run includes dead-code, `dead-code`, `architecture`, `flags --retirement` and `project info --entry-weight`; `flags` without `--retirement`, `project info` and `project workspaces` ignore them; each other command exits 2 when one of them is set), `--summary`, `--group-by` (owner, directory, package, section), `--include-entry-exports`, `--show-cascade` (report the export and member findings of unused files; by default the report hides them and counts them in `cascade_hidden`), `--max-file-size` (skip source files larger than N megabytes at discovery, default 5, `0` disables; declaration files are always analyzed)
- **Per-analysis production flags**: `--production-dead-code`, `--production-health`, `--production-duplication` (bare combined mode and `fallow audit`)
- **Bare command flags**: `--only-analyses`, `--skip-analyses` (select which analyses to run)
- **Health flags**: `--score` (project health score 0-100 with letter grade), `--min-score` (CI quality gate), `--max-cyclomatic` / `--max-cognitive` / `--max-crap` (per-function complexity thresholds; CRAP combines complexity with coverage), `--targets` (refactoring recommendations), `--effort` (filter targets by effort level: low/medium/high), `--coverage-gaps` (static test coverage gaps), `--coverage` (Istanbul coverage data for accurate CRAP scores), `--coverage-root` (absolute coverage-data prefix for CI rebasing), `--save-snapshot` (saves vital signs snapshot for trend tracking), `--trend` (compare against most recent snapshot)
- **Audit flags**: `--gate <new-only|all>` (controls whether only introduced findings or all findings affect the verdict), `--max-crap` (forwarded to the health sub-analysis; mirrors `health.maxCrap` in config), `--coverage` (Istanbul coverage data for accurate CRAP scores; falls back to `FALLOW_COVERAGE`, then `health.coverage`), `--coverage-root` (absolute coverage-data prefix for CI rebasing; falls back to `FALLOW_COVERAGE_ROOT`, then `health.coverageRoot`), `--only-analyses` / `--skip-analyses` (choose the sub-analyses with the bare `fallow --only-analyses` / `--skip-analyses` values; mirror `audit.deadCode`, `audit.health` and `audit.duplication`; the JSON report omits the block of a skipped sub-analysis and sets the additive `summary.dead_code_skipped`, `complexity_skipped` or `duplication_skipped`), `--no-css` (disable audit styling analytics), `--css-deep` (force deep styling analytics on when config disables it), `--no-css-deep` (skip project-wide styling reachability while keeping local styling checks)
- **Security flags and subcommands**: `--gate <new|newly-reachable>` (security candidate regression gate, exit code 8 on a matching candidate), `--surface` (include attack-surface inventory), `--file <path>` (candidate scope, also accepted after `security blind-spots`), `--runtime-coverage <path>` (runtime ranking signal), `--min-invocations-hot <n>` (runtime hot-path threshold), `security survivors --candidates <file> --verdicts <file> --require-verdict-for-each-candidate` (render verifier-retained survivor candidates, with optional complete-verdict gate), `security blind-spots` (group unresolved callee blind spots)
- **Init flags**: `--toml`, `--hooks` (scaffold pre-commit git hook)
- **Hooks**. Use `setup hooks install` or `setup hooks uninstall` with
  `--target git` for Git hooks or `--target agent` for agent gates.
  `fallow setup hooks status --format json` returns a single `hooks` object.
  Its keys are `git`, `claude`, `codex`, `codex_gate` and `grok`.
  `codex` describes the routing block in `AGENTS.md`.
  `codex_gate` describes the gate in `.codex/hooks.json`.
  This report has no `protocol_version` or `schema_version`.
  The `hooks-status` branch of `docs/output-schema.json` describes it.
  `setup agent install` reports `written` for new or updated Grok Build hooks and `unchanged` on a repeat install.
  `setup agent status` checks both the handler and the script.
- **Doctor**. `fallow doctor` runs local, read-only checks.
  It does not run analysis, write caches or reports, send telemetry,
  use the network, install dependencies or execute third-party code.
  It accepts human or JSON output on stdout and rejects `--output-file`,
  analysis flags and gate flags.
  - The JSON report has `kind: "doctor"`, `protocol_version: 1`,
    `schema_version: 1`, `root: "."`, `status`, `summary` and `checks[]`.
    Success and advisory warnings return 0.
    A required check that fails returns 2 with the complete report.
  - Remediation commands specify `cwd: "."` and a `mutating` flag.
    They retain a safe project-relative `--config` path.
    For external or unsafe paths, Fallow omits the command and asks the caller to reuse the private path.
  - Fallow checks `root`, `config`, `workspaces`, `plugins`, `type-aware`,
    `dependencies`, `cache`, `graph-cache` and `mutation-runner` in that order.
    New checks follow the existing checks. The last four checks are advisory.
  - `dependencies` (category `project`) warns when `node_modules` is absent,
    except for Deno projects that run without it.
    `cache` and `graph-cache` (category `cache`) check extraction and graph data separately.
    Each check reports the reason and size if Fallow cannot reuse the data.
    An absent cache passes.
  - `mutation-runner` (category `companion`) checks the installed Vitest version in `package.json`.
    It warns if Vitest is missing or unsupported and passes for a supported version.
    It skips projects that do not declare Vitest or select `node-test` or `bun-test`.
  - `sequential-invocations` (category `configuration`) is an advisory check (`required: false`)
    that Fallow appends only when a `package.json` script or a GitHub Actions or GitLab CI job
    runs multiple core analysis commands sequentially for the same scope.
    The report can contain more than one `sequential-invocations` entry when multiple scripts or jobs match.
- **Agent setup**. Use `setup agent install`, `setup agent status` and `setup agent uninstall`
  for Claude Code, Codex, Grok Build, OpenCode, Gemini CLI and GitHub Copilot.
  For individual steps, use `init --agents` for the guide or `setup hooks install --target agent` for the gate.
  Fallow marks managed content with a versioned `fallow:agent-install` marker.
  Stable options include `--dry-run`, `--force`, `--user`, `--approve`,
  `--strict`, `--no-strict` and `--without <guide|skill|mcp|hooks>`.
  - OpenCode uses `mcp.servers.fallow` in `opencode.json` with `type: "local"`,
    a `command` array and optional `environment`.
    User scope uses `$XDG_CONFIG_HOME/opencode/opencode.json` or `~/.config/opencode/opencode.json`.
    Fallow migrates a matching legacy `mcp.fallow` entry.
    If only `opencode.jsonc` exists, Fallow returns `manual_command` to preserve comments.
  - Gemini CLI uses an `@AGENTS.md` import in `GEMINI.md` and
    `mcpServers.fallow` in `.gemini/settings.json` or `~/.gemini/settings.json` for user scope.
  - GitHub Copilot and Claude Code share one `mcpServers.fallow` entry with
    `type: "stdio"` in the project file `.mcp.json`.
    Copilot uses `$COPILOT_HOME/mcp-config.json` or `~/.copilot/mcp-config.json` for user scope.
    A selective uninstall with `--harness` keeps shared files when another harness in that scope needs them.
    This includes `AGENTS.md`, `.agents/skills/` and `.mcp.json`.

  The `agent-install`, `agent-uninstall` and `agent-status` reports use
  `protocol_version: 1` and `schema_version: 1`.
  Each includes `fallow_version`, `root`, `evidence[]` and `next_actions[]`.
  Install and uninstall report `steps[]`. Status reports `surfaces[]`.
  Each skill location has a `skill` row for each of `fallow` and `fallow-setup`.
  Use `path` to identify the skill. Each step reports its `status` and `scope`.
  The `next_actions[]` entries include a `mutating` flag.

  The contract includes these step `reason` values:
  `skill_name_taken`, `skill_not_embedded`, `mcp_entry_unavailable`, `mcp_entry_foreign`,
  `machine_local_launcher`, `approval_not_requested`, `settings_local_tracked`,
  `manual_command`, `unsupported_harness`, `user_scope_unsupported`, `user_edited`,
  `invalid_json`, `invalid_toml`, `not_an_object`, `managed_block_malformed` and `symlinked_path`.

  In project scope, Fallow checks the target and its parent directories for symlinks.
  It skips dangling links and links outside the canonical project root.
  The step reports `skipped` with `symlinked_path`. The `path` field names the target and `detail` names the link.
  Fallow does not write, back up or delete through these links.
  It follows links inside the project, such as `CLAUDE.md -> AGENTS.md`.

  User scope follows links in the home directory.
  The project `.gitignore` check still applies to `--gitignore-claude`.
  The same project path restrictions cause these commands to exit 2:

  - `setup hooks install --target agent` for agent files
  - `init` and `setup hooks install --target git` for config files, `AGENTS.md` and `.husky/pre-commit` as applicable
  - `migrate` and `config rule-pack init` for output files
  - `coverage setup` for state files under `.fallow` and the coverage recipe
  - `setup ci-template gitlab --vendor <dir>` for each file under `<dir>`

  For a discovered config that it cannot edit, `config rule-pack init` prints a manual snippet.
  `init` skips a `.gitignore` update with a warning. Fallow does not check `.git/hooks`.

  Fallow manages a `fallow` MCP entry only if its command matches a launcher that Fallow writes.
  It rejects other entries with `mcp_entry_foreign` unless you pass `--force`.
  If Fallow cannot parse a config, `--force` saves the original as `<file>.fallow-bak` before replacement.
- **Environment variables**: `FALLOW_FORMAT`, `FALLOW_QUIET`, `FALLOW_TIMEOUT_SECS`, `FALLOW_MCP_MAX_OUTPUT_BYTES` (MCP server response cap in bytes; default `1000000`, at most 16 MiB), `FALLOW_MCP_ALLOW_ANY_ROOT` (MCP server: accept any tool-call `root`), `FALLOW_EXTENDS_TIMEOUT_SECS`, `FALLOW_COVERAGE`, `FALLOW_COVERAGE_ROOT`, `FALLOW_CACHE_DIR`, `FALLOW_CACHE_MAX_SIZE` (extraction cache size cap in megabytes; wins over `cache.maxSizeMb`), `FALLOW_PACKAGE_BASELINES` (set to `false`/`0`/`no`/`off` to ignore `workspaces.changedSince` for every run of the process), `FALLOW_API_URL`, `FALLOW_API_KEY`, `FALLOW_CA_BUNDLE`, `FALLOW_PRODUCTION`, `FALLOW_PRODUCTION_DEAD_CODE`, `FALLOW_PRODUCTION_HEALTH`, `FALLOW_PRODUCTION_DUPLICATION`, `FALLOW_REVIEW_GUIDANCE`, `FALLOW_REVIEW_ID`, `FALLOW_SUMMARY_SCOPE`, `FALLOW_AUDIT_CACHE_MAX_AGE_DAYS`, `FALLOW_AUDIT_CACHE_MAX_SIZE_MB`, `FALLOW_UPDATE_CHECK`, `FALLOW_CLAUDE_CODE_HINT` (set to `off`/`0`/`false`/`no`/`disabled` to suppress the Claude Code plugin hint on stderr), `FALLOW_MAX_FILE_SIZE` (per-file size limit in megabytes, mirrors `--max-file-size`; `0` disables), `FALLOW_SUGGESTIONS` (set to `off`/`0`/`false`/`no`/`disabled` to suppress the `next_steps[]` array in JSON output and the human `Next:` line; default on)
- **CI comment formats**: `pr-comment-github`, `pr-comment-gitlab`, `review-github`, and `review-gitlab` are stable machine-oriented markdown/envelope formats for bundled CI integrations. Wording, grouping, and markdown presentation can improve in minor releases, but marker comments, review fingerprints, and documented control variables such as `FALLOW_SUMMARY_SCOPE`, `FALLOW_REVIEW_GUIDANCE`, `FALLOW_REVIEW_ID`, `FALLOW_BOT_LOGIN`, and `FALLOW_MAX_COMMENTS` remain compatible. Scoped envelopes carry `meta.review_id`, and generated summary, inline, and resolution bodies repeat the exact scope marker so reconciliation cannot cross review jobs; unscoped jobs see only unscoped bodies.

  Duplication issues in CodeClimate output carry the inclusive `location.lines.end`
  plus `other_locations[]` ranges for the other instances in the clone group. Both
  fields are additive and omitted from non-duplication point findings. Inline review
  comments render those peer ranges with repository-root-relative paths, identify the
  clone with its stable `dup:` handle instead of its report-order ordinal, and anchor
  an added-mode comment to the first added line inside the matched range.

  Inline finding reconciliation follows explicit Fallow lifecycle state. An owned discussion without a Fallow resolution marker deduplicates a current finding even if a reviewer manually resolved the provider thread, and receives exactly one marker reply when the finding disappears. A marker closes that lifecycle permanently; a provider-reopened old thread is closed again without another reply, while a current recurrence receives a fresh discussion that can later be resolved once independently. SHA-qualified and legacy bare resolution markers remain compatible, but SHA inequality alone is never treated as force-push or recurrence evidence. Unattached legacy GitHub markers are associated best-effort with the nearest preceding open lifecycle in provider creation order because comments without a root id cannot prove their original generation. When `FALLOW_BOT_LOGIN` is set, only that exact posting username authenticates root findings and resolution replies. When unset, GitHub uses provider-native bot metadata, while GitLab also matches notes to the authenticated token owner returned by its current-user API. The sticky comment of `ci post-pr-comment` follows the same ownership rule; on GitHub an unset variable also accepts the login that `GET /user` returns for the token. The variable does not identify lifecycle generations. Fallow reads its markers only at the end of a body: the fingerprint or resolution marker on the last non-blank line, or on the line before a final review-id marker, and the review-id marker on the last non-blank line. Marker text in other lines is quoted content.
- **Review envelope conclusions**: `fallow-review-envelope/v3` defines `meta.check_conclusion` as the quality-gate result independently of whether inline findings were selected. A passing gate can therefore carry review-visible findings, and an incomplete required analysis can fail without an inline finding. The value is `failure` when an enforced gate of the run fails, on a live run and on `fallow report --from`. A gate that the run does not enforce, for example with `--report-only`, does not set `failure` through this rule. The findings, the audit verdict or an incomplete required type-aware analysis can still set it. A saved `audit-brief` report has no `gate_outcomes`, so its envelope takes the conclusion from the audit verdict and the `--type-aware-require` state, and it does not show a failed `parse-error` gate. Versions v1 and v2 retain their historical finding-derived conclusion semantics.
- **Health config fields**: `health.coverage` and `health.coverageRoot` are stable fallbacks for standalone health, bare combined mode, `fallow audit` (both the head pass and the base attribution pass), and the MCP `audit` / `check_health` tools (their typed route and their CLI fallback alike) when the matching CLI flag or tool parameter and the env var are omitted. A relative `health.coverage` resolves against the analysis root on every surface, including the programmatic existence check. Structured errors keep their codes: a missing map is `FALLOW_INVALID_COVERAGE_PATH`, whose `context` always reads `health.coverage` whichever layer supplied the path, while a relative root is `FALLOW_INVALID_COVERAGE_ROOT`, whose `context` names the supplying layer. The Node-API bindings are the documented exception: they take `coverage` / `coverageRoot` as explicit options only and read neither the env vars nor the config fields, so embedders that want the shared precedence resolve it themselves before calling.
- **Generated hook-script env vars**: `FALLOW_GATE_MIN_VERSION` (consumed by
  the generated `fallow-gate.sh` in the target project's Claude hooks
  directory; written by `fallow setup hooks install --target agent` or
  `fallow setup agent install`; controls the minimum fallow version the gate accepts;
  the default is hand-bumped each release, with the generated
  `crates/cli/src/setup_hooks/fallow-gate.sh` as the source of truth; empty
  string disables), `FALLOW_GATE_DEBUG` (any
  non-empty value makes the same script log a stderr notice when it skips a
  command it does not classify as a `git commit` or `git push`),
  `FALLOW_GATE_REPORT` (the path of the full JSON report that the script
  writes on a block; the default is `.fallow/gate-report.json`, and a
  relative path resolves against the audited tree) and `FALLOW_GATE_OUTPUT`
  (`json` makes the script print the full JSON report on stderr on a block,
  as scripts before the compact block message did; any other value keeps the
  compact block message) and `FALLOW_GATE_STRICT` (`1` makes the script exit
  2 instead of 0 when it cannot run the audit of a git commit or push;
  `0`, `false`, `no` and `off` keep the fail-open default; an empty or unset
  variable uses the value that `fallow setup agent install --strict` or
  `--no-strict` wrote into the script as `GATE_STRICT`)
- **Agent gate block message**: on a block, the generated `fallow-gate.sh`
  writes to stderr the line `fallow-gate: blocked by fallow <version> at
  <binary>`, a verdict line, one indented line per finding that caused the
  block (`<kind> <path>:<line> <name>`, at most 50 lines, then a count of
  the rest), and the line `fallow-gate: full report: <absolute path>`. The
  exit codes do not change: 2 blocks, 0 passes or fails open.

- **Saved baseline files state which command wrote them** (v3 record): a v4 file has no `kind`, a file without the section of the command exits 2, and a save adds a section to the file. See [Baseline files in v4](#baseline-files-in-v4-2026-12-23). In v3, every baseline `--save-baseline` writes carries a top-level `kind` string of `dead-code`, `dupes` or `health`, spelled exactly as the matching envelope root kinds. Treat the token set as CLOSED PER RELEASE: one release writes only these three tokens, and a later release that adds a command that saves a baseline adds a token. That is why `baseline_staleness.saved_by` (below) is documented as an OPEN set: a reader must accept a token from a newer release. The member is additive and the file format is otherwise unchanged, in both directions. A baseline saved by an earlier release carries no `kind` and loads on all three commands exactly as it did, with the keys it carries deciding which format it is. A baseline saved by this release loads on a binary that predates the member, because no baseline format rejects unknown fields; a `kind` value a newer fallow writes loads too, because the member is never read back through the typed structs. The three formats' own key lists deliberately do not include `kind`: it is the one key all three write, so listing it would make every format declare every other one.

  A load whose `kind` names another command warns on stderr, naming both commands and the path, carries `unrecognised_format: true` and `saved_by` (see below), suppresses nothing and trips `--fail-on-stale-baseline`. A `kind` token that this version does not know gets the hedged note that a file with no `kind` gets, and no `saved_by`. It does not fail a run that armed no gate. `fallow audit` checks every baseline it loads and reports every mismatch, not the first, and its own `gate_outcomes["stale-baseline"]` still stands down because no audit judges a baseline.

  A `--save-baseline` whose destination carries a different `kind` is REFUSED with exit 2, naming both commands and the path, because a save rewrites the whole file and would destroy it; the remedy is one path per command, and there is no override flag. A destination with no `kind`, an unreadable one and an absent one are all overwritten silently, a destination this command wrote is overwritten silently, and a re-save therefore adds `kind` to a file saved by an earlier release with no note.

- **Dead-code baselines store line-free canonical keys** (2026-09-28): a dead-code `--save-baseline` writes `"identity": "dc1"` (in v4 in the `dead_code` section, in v3 at the top level) and fills every category array with canonical keys. A canonical key is the readable input of the `finding_id` hash: the rule token, the root-relative path and the names, joined by `:` (for example `unused-export:src/utils.ts:helper`). A key never holds a line, a column or a suppression reason. Each part escapes `%` as `%25` and `:` as `%3A`. The file repeats a key once for each occurrence, and N saved occurrences hide at most N current findings with that key. The arrays stay sorted, so a line shift does not change the file.

  Legacy read support (v3 record): in v4, a v3 file or a baseline without `identity` exits 2 and names `fallow migrate v4`. No v4 report has `baseline_staleness.format`. In v3, a dead-code baseline without `identity` still loads. Each legacy entry matches only its exact old form and hides every current finding with that key, as before. Some old forms hold a line (stale suppressions, misplaced directives, catalog references), so these entries go stale after a line shift and the existing `baseline_staleness` output reports them. Run `--save-baseline` once to rewrite the file in the new form. A run that loads a legacy file prints a note on stderr in human output, and the JSON envelope sets the additive optional member `baseline_staleness.format` to `legacy` (absent for a current baseline, and never set by `duplication` or `health`). Neither fails the run. `--fail-on-baseline-growth` counts each extra occurrence of a canonical key as growth. When the base file is legacy and the head file is `dc1`, the gate translates each legacy key to its canonical key and compares by key and count, so an upgrade commit that removes one finding and adds another still fails. A category that holds a legacy key with no unambiguous translation (a key with a line, a bare package name, a catalog or component-contract key without the path or component name, a policy-violation key, a barrel key) is compared by its entry count. A baseline with an `identity` value that this version does not know fails with exit 2. An older fallow reads a `dc1` file without error, but its keys match nothing, so save the baseline again when you downgrade. The `duplication` and `health` baselines do not change.

- **Combined comments render through `fallow report --from`**: the bare combined run's `pr-comment-github` and `pr-comment-gitlab` bodies are NOT reproduced byte-for-byte by `fallow report --from` over that run's saved envelope, unlike every single-analysis command's. Combined mode renders a richer multi-gate presentation the generic saved renderer has no input for, so `report --from` produces the generic body for a combined envelope. The machine formats (`codeclimate`, `sarif`) are byte-identical on combined as everywhere else. A repository that needs the combined presentation renders it from the direct run. The parity suite pins both halves of this, so the difference cannot change silently.
- **`fallow report --from` renders markdown** (2026-10-02): `--format markdown` is a supported `report` target for saved `dead-code` (grouped and ungrouped), `duplication`, `health` (grouped and ungrouped) and bare combined envelopes. The document is byte-identical to the live `--format markdown` run with the same flags. A saved `audit`, `security` or `fix` envelope, and a combined envelope with type-aware evidence, exit 2 with a reason on stderr. The combined envelope does not record `--group-by`, so the saved markdown of a grouped combined run has an ungrouped dead-code section and no `## Health by <mode>` section.

### External plugin format

- **Plugin file structure**: as documented in `docs/plugin-authoring.md`
- **Detection types**: `dependency`, `fileExists`, `all`, `any`

### Type-aware protocol

- **Stable starting point**: wire protocol version 6 is the first stable
  contract between Fallow and the optional `fallow-type-aware` companion.
  Version 7 adds the closed `svelte-virtual-module-exports` semantic gap reason.
  Version 11 adds the `dependency-hook` contract relation: an optional
  member of a dependency contract that keeps the declaration.
  Version 16 adds `data.entry_points` and `entries[].entry_point_indexes` to
  the `api-surface` result. The Rust wire types reject unknown fields,
  so a Fallow of version 15 cannot read a version 16 response. A companion of
  version 15 refuses a version 16 request with `unsupported protocol_version`,
  and Fallow then names `fallow setup type-aware setup`.
- **Exact-version pairing**: the native binary and companion package must have
  the same Fallow version. The backend version and supported operations come
  from `crates/engine/type-aware-protocol.json`.
- **Evolution**: additive response fields may be introduced when older readers
  can ignore them. Removing or changing an operation, envelope, or required
  field requires a new wire protocol version and a documented compatibility
  path.
- **Pre-stable protocols**: development-only protocols before version 6 are
  rejected and are not part of the compatibility guarantee.
- **Experimental backends**: the manifest `backend` object stays the default
  backend. `experimental_backends` lists opt-in backends, and
  `FALLOW_TYPE_AWARE_BACKEND` selects one of them. That variable, its values,
  and the experimental backends are not part of the compatibility guarantee.
  Their evidence never makes a fix eligible.

### Coverage inventory upload blob

`fallow coverage upload-inventory` posts a versioned JSON body. The `version`
field is informational: every field added after version 1 is optional and
omitted when empty, so the shape itself is the compatibility mechanism and a
reader never branches on the version to parse the body.

The CLI sends the body with `Content-Encoding: gzip`. A custom `--api-endpoint`
without gzip support must answer with HTTP 415. The CLI then sends the
uncompressed body once, when that body is at most 26,214,400 bytes (25 MiB).
The other upload commands do not compress their bodies.

The CLI checks two size limits before it sends a request. The JSON body can be
at most 104,857,600 bytes (100 MiB), and the gzip body at most 26,214,400 bytes
(25 MiB). A larger inventory exits with code 11.

- **Version 1**: `gitSha` plus `functions[]`, each carrying `filePath`,
  `functionName`, `lineNumber`, and the protocol `identity` block. A version 1
  body stays valid and stays readable; nothing was removed or retyped.
- **Version 2**: adds optional per-function `cyclomatic` and `cognitive`
  (`u16`, McCabe and SonarSource respectively, omitted when the walk could not
  pair a function to a complexity result) and an optional `churnByPath` map
  keyed by the same `filePath` shape `functions[]` uses. Each key is the
  `filePath` of at least one entry in `functions[]`, so the map never has
  more keys than the inventory has files.
- **Additive `ownershipByPath`**: optional map keyed by the same `filePath`
  shape `functions[]` uses. Each entry carries `{ "ownerCount": N }`
  (`1..=10_000`) from the configured `codeowners` file or auto-discovered from
  the analysis root, without usernames or email addresses. Unmatched files,
  ownerless rules, GitLab `!` negated files, and out-of-scope files are
  omitted. Omitted when no CODEOWNERS file is found, when the file cannot be
  read or parsed, or when no inventory file has an owner.
- **Version 3**: adds an optional `callerEdges` map keyed by the callee's
  `identity.stable_id`, each entry listing the importer `file` values and the
  `symbols` they import. Import-edge granularity, not file:line call sites.
  Emitted only for `upload-inventory --with-callers`.

Version 3 bodies also carry a `callerEdgeLimits` header alongside `callerEdges`:
`maxSitesPerFunction` and `maxSymbolsPerSite` name the size guard the producer
applied, and `truncatedFunctions` counts callees whose importer list was cut. A
reader needs all three to report a fan-in honestly, because a callee with
exactly `maxSitesPerFunction` importers is indistinguishable from a truncated
one without the count. The header is absent whenever `callerEdges` is, so a
version 1 or version 2 body keeps its exact wire shape.

- **Version 4**: adds an optional top-level `routes` array and an optional
  per-function `routeIds` array. Each route has `id`, `pattern`, `method`
  (`null` when the route serves any method), `file`, `files` and `framework`.
  `routeIds` names the routes whose files can statically reach the file of the
  function through runtime imports. Emitted only for
  `upload-inventory --with-callers`, and only when the project has routes of a
  supported framework. The `framework` values are `nextjs`, `remix`,
  `sveltekit`, `nuxt`, `tanstack-router` and `elysia`. The set is open: a later
  version can add a value.

A `routes` pattern comes from the source, never from a request path. For
`nextjs`, `remix`, `sveltekit` and `nuxt` the pattern comes from the route file
name. For `tanstack-router` it comes from the string argument of
`createFileRoute`, and `method` is `null`. For `elysia` it comes from route
calls such as `app.get("/repos/:repo", handler)`, joined with the `prefix` of
the instance, the `.group()` prefixes and the mount prefixes of `.use()`. The
`file` of an Elysia route is the file of its handler. An Elysia route whose
path or prefix is not a string literal is not in `routes`.
Dynamic segments keep the spelling of the framework (`[id]`, `$id`, `:id`). A
`routeLimits` header travels with `routes`: `maxRoutes`, the
`maxRoutesPerFunction` cap that applied, `droppedRoutes` and
`truncatedFunctions`. When `routes` is present, a function without `routeIds`
has no detected route that reaches it. When `routes` is absent, route reach is
unknown.

Complexity, churn, importer edges, entry routes, and the size-guard headers are
descriptive context. None of them gates a verdict, an actionability decision, or a
confidence level.

## What may change in minor/patch versions

These are explicitly **not** covered by the stability guarantee:

- **New fields** may be added to config, JSON output, or plugin format (additive changes)
- **New rules** may be added
- **New plugins** may be added to the built-in set
- **Detection accuracy**: false positive/negative rates may improve
- **Churn-derived numbers**: recency-weighted commit scores, hotspot ranking, `stale_days`, bus-factor and ownership signals, and the routing experts computed from them are functions of the analyzed history and of where the window boundary falls. They move when history moves. They are reproducible for one commit (see the behavior change below), not stable across commits or across releases that change the weighting.
- **Human-readable output**: terminal formatting, colors, wording
- **Performance characteristics**: timing, memory usage, parallelism
- **SARIF output details**: beyond what the SARIF spec requires
- **LSP protocol details**: diagnostics, code actions, Code Lens behavior
- **Rust crate APIs**: all workspace crates, including `fallow-engine`, are
  integration surfaces for Fallow's own CLI, MCP, NAPI, and editor adapters,
  not supported external semver APIs. Their Rust types and functions may change
  in a minor release. Stable consumers should use the versioned JSON, CLI,
  npm, or protocol surfaces documented above. `fallow_engine::programmatic::runtime_json`
  is an internal protocol bridge. New command families expose typed
  `run_*` output before adding JSON at protocol boundaries.

## Deprecation process

When a stable interface needs to change:

1. The old behavior is deprecated with a warning in the current major version
2. The new behavior is available alongside the old one
3. The old behavior is removed in the next major version

## Suppression comments in v4

Use the report code in a file or next-line comment. For example,
`// fallow-ignore-next-line unused-export` suppresses that finding on the
next line. Use `boundary-violation` for imports, `boundary-call-violation`
for calls, and `boundary-coverage` for files outside all zones. A scoped policy
target has the form `policy-violation:<pack>/<rule>`.

Each unknown token produces a `stale-suppression` finding. The fix action
includes a suggested code. Valid tokens in the same comment still apply.
A comment with only unknown tokens suppresses nothing.

## Migration to v4

Fallow 4 rebuilds project caches on first use. It keeps your Impact opt-in,
records and first recorded date. The next write upgrades the Impact store.
Fallow 3.59 can no longer write that store after Fallow 4 writes it.

Rust integrations that construct analysis options must use the
[named flags for v4](fallow-core-migration.md#analysis-options-in-v4).
The CLI, JSON reports, configuration files and cache payloads keep their
separate fields.

Use the Fallow 4 binary for the migration. Run `npx fallow@4 migrate v4` to
preview the edits. Review the diff and the notes, then run
`npx fallow@4 migrate v4 --write`. To keep v3 defaults, add
`--preserve-v3-defaults` to both commands. On 3.59,
`fallow migrate v4 --format json` uses the v3 report envelope.

In v3, duplication analysis skipped only `**/*.test.*`, `**/*.spec.*`,
`**/__tests__/**` and `**/__mocks__/**`. In v4, `duplication.tests.ignore`
defaults to `true` and excludes all detected test files (including `**/test/**`,
`**/tests/**`, `**/*.stories.*` and `**/*.e2e.*`), even when `ignoreDefaults`
is `false`.

To keep the exact v3 file set, `migrate v4` writes `duplication.tests.ignore`
set to `false` and adds those four patterns to `duplication.ignore`. It does
this when the config has one of these settings, and always with
`--preserve-v3-defaults`:

- a `threshold`, a duplication baseline or `ignoredClones`
- the severity `error` for `introduced-clone-group`, in `rules` or in an
  override
- `audit.failOnFindings: true`, unless `audit.duplication` is `false` or
  `introduced-clone-group` is `off`

To use the v4 file set, set `duplication.tests.ignore` to `true` and remove
the four patterns. When the config already has a `duplication` section with only
v4 names, the migration does not change it. It prints a required step with the
settings for each file set.

When a v3 config sets `ignoreDefaults: false` or configures `tests.minTokens`
or `tests.minLines` without setting `tests.ignore`, `migrate v4` sets
`duplication.tests.ignore` to `false` without adding the four patterns. Other
ungated configs without `--preserve-v3-defaults` inherit
`duplication.tests.ignore: true`. Configs that receive `duplication.tests.ignore`
require Fallow 4.0 or later because Fallow 3.59 rejects that field.

`fallow migrate` also writes `duplication.tests.ignore: false` when it reads a
jscpd config with a `threshold` from 0 to 100. It reports another value and does
not write it. It does not add the four patterns, because
jscpd counts these files. The percentage can thus be higher than in Fallow 3.
The command prints a note with the patterns that `duplication.ignore` does not
have. It never changes an existing Fallow config.

When only a script or a CI file sets a duplication threshold, the migration
does not change the config. It prints the `duplication.tests.ignore` and
`duplication.ignore` settings as a manual step with the file and line. It does
the same for a command that fails on each clone group, for example
`fallow dupes --fail-on-issues`.
V3 ignored `--threshold 0`, and v4 fails on any duplication above 0%. The
migration tells you to remove the option. It also names `--dupes-threshold`,
which v4 does not have.

If a config sets `ignoreDefaults: false` and extends a config that now has the
patterns, the migration prints the `duplication.ignore` value that keeps the
test files.

### Gates that depend on a v3 default

V4 lowers some rules from `error` to `warn`, so a command that failed on such a
finding in v3 can pass in v4. The migration finds these commands in package
scripts, CI files, shell scripts, task files and program code. It prints one
required step with the file and line of each command and the `rules` settings
that keep the gate. This covers `fallow audit`, `fallow health`,
`fallow dead-code`, a run without a command, and the steps of the Action and
the GitLab template. The step does not name a command that also fails on
warnings, or a rule that the config sets.

A config with a `maxFileLines` limit gets this step also when the migration
finds no command, because the user chose that check.

A command can read the config of another directory, for example with `--root`,
`--config`, `cd` or `working-directory`. The step then names that config, and
the migration does not change it. For a workspace filter such as
`pnpm --filter app`, or for program code that sets a working directory, the
migration does not know the config. The step then says "the config that the
command reads".

`audit.worsened: error` is a choice for a gate that fails. For this setting the
migration writes `error` for the complexity rules that the config does not set:
`high-cyclomatic-complexity`, `high-cognitive-complexity` and
`high-crap-score`. It also writes `long-file` when the config has a
`maxFileLines` limit.

A `fallow security` command is a gate with `--gate`, `--fail-on-findings` or
`--ci`, or when a security rule has the severity `error`. The migration adds
`--candidates` to such a command in a package script or a CI file, because v4
otherwise exits 2 for findings without source evidence. Fallow 3.59 does not
have this option. The migration does not add it when the config has
`security.candidates`. If it cannot edit the command safely, it prints a
required step with the file and line. It also prints the step for a command
with `--root` or `--config`, and when another config of the project has
`security.candidates`.

Check these commands by hand:

- a command that a program makes from variables
- a command text in a JavaScript or TypeScript file that has no process call
  and no export
- a GitLab job that extends a job of another file: the scan does not follow
  the `cd` of that job

You can run the migration again on a migrated project. It then finds the same
gates.

In the pull request that migrates, the base branch still has the v3 baseline.
`--fail-on-baseline-growth` compares the v4 baseline with that file. If the v3
health baseline has counts only for each file, the gate adds the v4 counts of
the functions for each file.

V4 can find more than v3 in the same code. If you save the baseline again in
that pull request, the gate exits 1 and lists the keys of these findings for a
review.

Fallow 4.0.0 exits 2 for a v3 base file. Later versions exit 2 only when the v3
file does not have the data for a comparison. Then remove
`--fail-on-baseline-growth` and `--baseline-base` in that pull request, check
the baseline by hand, and add the options again after the merge.

The migration of Fallow 3.59 does not add the v3 file-set settings. If you
already ran it, run `npx fallow@4 migrate v4 --preserve-v3-defaults`, or add
them manually.

In v4 a written `off` wins even when `--only-rules` names the rule. The
report lists a disabled rule in `workspace_diagnostics` when you name its
code or select a group that would run it if its severity were unset.
The migration removes top-level `off` settings that v3 treated like an
unset value and keeps path overrides. If an extended config disables
`coverage-gaps`, the migration names the file and stops when a scanned
script uses `--coverage-gaps`. Remove the inherited setting to keep using
the flag.

The migration keeps `private-type-leak: off` because that setting
also disables the check under `--type-aware`. If a script selects it, remove
either the selection or the setting before migrating. The migration also
keeps `low-signal-test: off`, because an unset value now reports findings.

Two defaults change even with `--preserve-v3-defaults`.
`deprecated-export-in-use` and `low-signal-test` were off unless selected in
v3 and default to `warn` in v4. A written `off` would silence explicit
selections, so the migration leaves an unset rule unset. If you never select
these rules, you can set them to `off` to keep the previous behavior.

Use the code from `findings[].rule` in `rules`, `overrides[].rules`,
`--only-rules`, `--skip-rules`, suppression comments and `fallow explain`.
The manifest uses that code as its `id`. SARIF uses `fallow/<code>`.
A changed SARIF rule ID can cause GitHub Code Scanning to close an old alert
and create a new one. Review affected dismissals and reapply them as needed.
The security identifiers `sec1` and `secg1` keep their hash inputs.

| Previous config key | New code or group |
| --- | --- |
| `complexity-cyclomatic` | `high-cyclomatic-complexity` |
| `complexity-cognitive` | `high-cognitive-complexity` |
| `complexity-crap` | `high-crap-score` |
| `complexity-file-lines` | `long-file` |
| `coverage-gap` | `coverage-gaps` |
| `security-sink` | `security-sinks` |
| `security-client-server-leak` | `server-leaks` |

A function over two thresholds produces two findings with separate IDs,
severity levels and suppressions. Both rows count in `summary.total_findings`
and `summary.by_rule`. Ranking, `--top`, `functions_above_threshold` and
saved health baselines count the function once. The human, Markdown and
GitHub job summary tables show the function one time and mark each exceeded
threshold. Use the `complexity` group for all thresholds. The combined `high-complexity` code is retired.
The `coverage-gaps` group contains `untested-file` and `untested-export`.
The migration removes a top-level v3 coverage setting of `off` so that
`--coverage-gaps` can still enable both rules. In v4 an explicit `off`
disables the rule even when the flag is passed. Path overrides stay in effect.

Use groups to configure, select or suppress related rules. In one rules
object, a code takes precedence over a group regardless of key order.
The usual inheritance and file override order applies between objects.
A group suppression has one reason and can produce one stale finding.

The `security-sinks` group covers the sink catalogue. The `server-leaks`
group covers `client-server-leak` and `server-only-import`. Explicit `off`
disables a rule on every command. To enable `hardcoded-secret` or
`secret-to-network`, set the individual code to `warn` or `error`.
The migration moves `security.categories` into `rules`. Use
`security.candidates` to list enabled rules or groups that should report
matches without source evidence. For example, to see hardcoded secrets,
set `rules.hardcoded-secret` to `warn` and include `hardcoded-secret` in
`security.candidates`. `--candidates` widens the scope for all
enabled security rules. The default migration adopts the v4 evidence filter.
`--preserve-v3-defaults` retains the v3 detection scope and creates
`.fallowrc.json` if needed.

For `client-server-leak`, the default report requires a sensitive name such as
`DATABASE_URL`. Fallow selects one trace per client root. It prefers the shortest
trace with a sensitive name. If this selects a different module, the finding ID
and group ID can change.

Fallow counts a trace with only ordinary names such as `PORT` once in
`matches_without_source_evidence`. Use `--only-rules client-server-leak` to see
all matches for this rule. Fallow excludes public names such as `NODE_ENV` in
both modes. If the default filter would hide every failure, `--gate new`
exits with code 2. Add `--candidates` to keep those failures and exit with code 8.

The [pinned corpus](rule-precision.md#default-security-categories)
had no `server-only-import` findings to measure. To include this rule,
set `"security": { "candidates": ["server-only-import"] }` or run
`fallow security --candidates` for all enabled rules. An explicit `off`
still disables the rule.

The migration updates config keys, baselines, suppression comments and
commands in workspace `package.json` scripts. It also checks GitHub workflows,
Fallow Action inputs, `.gitlab-ci.yml` and local GitLab includes. In a workflow
expression it updates `steps.<id>.outputs.issues` to `steps.<id>.outputs.findings`
only for a Fallow step in the same job. It lists steps pinned to a commit or
a release before 3.59 for manual review. Check each path and line in the notes.
Check the GitLab project and group variables separately.

For example, the v3 command `fallow dead-code --unused-deps` becomes
`fallow dead-code --only-rules unused-deps,misplaced-deps`. Both groups
are needed to keep the v3 findings. A v3 boundary setting applies to
`boundary-violation`, `boundary-coverage` and `boundary-call-violation`.
The migration keeps explicit severities for those rules.

The three boundary rules default to `error`, as `boundary-violation` did in v3.
`fallow architecture` and a run without a command thus exit 1 on a violation of
the declared boundaries. `fallow audit` exits 1 on a violation that its gate
counts, by default a new one. The rules defaulted to `warn` in
4.0.0-rc.1. A v3 config that sets `boundary-violation` to `warn` or `off` needs
the migration. Without it, the other two rules use their default.

Use `baselines.deadCode` in the config. The v4 baseline container and the
version 3 regression file use `dead_code` and snake_case settings.
The v3 duplication mode names (`strict`, `mild`, `weak` and `semantic`) are
rejected with exact replacements (`exact`, `exact` with
`normalization.ignoreStringValues: true`, and `loose` with
`normalization.consistentIdentifiers: false` to keep v3 matches).
`fallow migrate v4` upgrades those v3 mode names and `baselines.dead_code` in
config files.
The migration writes embedded counts to `fallow-regression.json`. It upgrades
schema 1 and 2 files at that path. To include a second file, use its path
relative to the project root. The migration keeps the saved counts, timestamp
and Git revision. Saving a new baseline would accept the current counts.

```sh
fallow migrate v4 --regression-baseline ci/counts.json
fallow migrate v4 --regression-baseline ci/counts.json --write
```

The migration keeps `coverage-gaps` in saved suppression keys and changes
`security-sink` to `security-sinks`, `security-client-server-leak` to
`server-leaks`, and `weakened-tests` to `weakened-test`. A target contributes
to the hash in `finding_id`. Read the new ID from a fresh report.

The JSON report of an analysis run has an integer `exit_code`. It is equal to
the exit code of that run, on stdout and in the file of `--json-file`. This
applies to bare `fallow`, `dead-code`, `architecture`, `duplication`, `health`,
`security`, `flags` and `audit`. It also applies to `config cache clear`,
`setup agent install`, `setup agent uninstall`, `coverage setup --cloud --wait`
and `mutation verify-tests`.

These reports have a different meaning of `exit_code`:

- `fallow report --from` keeps the `exit_code` of the saved run. The process
  exits 0 when the render succeeds.
- A `review-github` or `review-gitlab` envelope has the `exit_code` of its run.
  When `fallow report --from` renders a saved report, the envelope keeps the
  `exit_code` of the saved run. For `audit --brief`, this is the advisory exit
  code of the brief, also when `meta.check_conclusion` is `failure`.
- `audit --brief`, `audit --decisions` and the walkthrough are advisory. A
  `fail` verdict does not change their `exit_code` or the process exit code.
  An incomplete required comparison gives 2, and an unmet
  `--type-aware-require` gives 1.

If Fallow cannot write a report file, the process exits 2, with or without
findings and also with `--report-only`. This applies to `--output-file`,
`--json-file`, `--sarif-file`, `--save-baseline`, `--save-regression-baseline`
and `--save-snapshot`. It also applies to the three files that the GitHub
Action and the GitLab template request for a pull request comment. The comment
itself still prints. A failed write keeps the old content of the file.

- When only the file of `--sarif-file` or `--json-file` fails after the
  analysis, the report on stdout is complete and its `exit_code` is 2. Version
  3 kept the exit code of the findings for `--sarif-file`. `security` printed
  an error document in place of its report.
- When a save option fails, stdout has an error document in place of the
  report. The saved file is the purpose of that run.
- When another output fails after Fallow wrote the file of `--json-file`,
  Fallow changes the `exit_code` in that file to 2. If Fallow cannot change
  the file, it empties the file. If it cannot do that either, for example
  because the file became read-only, it prints an error. A device or a named
  pipe keeps the first document. A file that another process replaced in the
  meantime stays as it is.
- When a requested pull request file and a report option name the same file,
  the run exits 2 before the analysis.
- When a report option names a pipe and the reader closes it before the end of
  the report, the exit code does not change. The same applies to
  `fallow | head`.
- A trace option of `dead-code` replaces the findings report. With
  `--sarif-file` or `--json-file`, the run exits 2 before the analysis.

Findings and completeness answer different questions. Thus `exit_code` can be
2 when the audit `verdict` is `pass` or a gate has a different status. A CI
job must use the `exit_code` at the root of the report.

Dead-code and
architecture findings use `error` and `warn` for severity. Per-file rules take
precedence over project defaults. Health and security retain their own priority
levels.

Replace `fallow fix --yes` in scripts. Both `--yes` and its alias `--force`
require `--plan`, even when a tool supplies a pseudo-terminal. Without a
plan they exit with code 2. At a terminal, run `fallow fix` without either
flag to confirm the proposed changes at the prompt. A negative answer or
end of input cancels the command with exit code 2. If the preview fails,
for example because a file has mixed line endings, Fallow shows the cause
and writes no files. Correct the problem or narrow the scope and try again.

Save the preview with `fallow fix --dry-run --format json > plan.json`.
Review the edits. After approval, run `fallow fix --plan plan.json` with
the same scope and policy options. To read the approved preview from
standard input, use `fallow fix --plan - < plan.json`. If a diff also
scopes the fixes, pass it in a separate file with `--diff-file`.

A bare run now exits 1 on an enforced failure in every format. For a job
that only publishes a report, use `fallow --format json --report-only` or
`fallow --format sarif --report-only`. Read `gate_outcomes` for the verdicts.
Keep `--fail-on-findings` or `--ci` to promote warnings and check every clone
group. The GitHub Action and GitLab template keep their own findings switches.

An incomplete required comparison exits 2 even with `--report-only`. A report
can still contain a skipped gate or an unapplied scope. Fetch the base ref
and its history for a changed-file analysis. Run a whole-project baseline
gate at the scope of the saved baseline. A valid empty diff still exits 0.

## Notable behavior changes within v4

- **A joined `import()` of a whole package credits no file** (2027-01-02, [#8255](https://github.com/fallow-rs/fallow/issues/8255)): fallow 4.3.0 credited every file below `root` for `import(path.join(root, file))`. Fallow now ignores such an import when no static text narrows the file name and the folder holds the project root or a workspace package, or is a parent folder of the importing file. Such an import also no longer credits the importing file itself. Compared with 4.3.0, a project can get new findings, such as `unused-file` and `unused-export`, and exit with code 1. A baseline saved with 4.3.0 does not hold them. For these imports, the results match 4.2.0 again. No output field changes, and no `schema_version` moves. The parse cache version and the graph cache version change, so the first run after the upgrade analyzes all files again.
- **The `fallow` binary of a GitHub release also starts the LSP and MCP servers** (2027-01-01): the `fallow-<platform>` asset and the `fallow` file of the release archives are now the multicall binary that the `@fallow-cli/*` npm packages ship. Before, they were a separate CLI binary. When the first argument is `lsp-server` or `mcp-server`, the binary starts that server. Before, this argument was an unknown command and exited 2. When the file name of this binary is `fallow` (`fallow.exe` on Windows), `fallow setup agent` can now register it as the MCP launcher (`<path>/fallow mcp-server`) if it finds no `fallow-mcp` in the project or on `PATH`. Before, it registered no MCP server in that case. This stays so under another file name, such as the download name `fallow-linux-x64-gnu`. The analysis commands give the same output and exit code. The file is 10% to 20% larger, which depends on the platform. The asset names, the signature files, and the separate `fallow-lsp` and `fallow-mcp` binaries do not change. A binary from `cargo install fallow-cli` has no servers
- **`fallow audit` reports new callers of already-unlisted packages and binaries as introduced** (2026-12-29, [#7971](https://github.com/fallow-rs/fallow/issues/7971)): the `new-only` gate still keys each unlisted-dependency or unlisted-binary finding by package or binary name, and also compares the root-relative caller files and `package.json` script names in the base snapshot. Editing an existing caller no longer hides a new import or binary call in another changed file or a new package script. A net-zero move between files or a package script rename stays inherited. Known limit: a removed caller (including one removed on merged `main`) offsets one unrelated new caller. The base snapshot cache version bumps so stale cached bases compute again. No `finding_id`, output field, or `schema_version` changes.
- **The `parse-error` gate covers duplication** (2026-12-29, [#7876](https://github.com/fallow-rs/fallow/issues/7876)): `fallow duplication` accepts `--fail-on-parse-error` and reads `failOnParseError`. A bare run and an audit count the files that their duplication analysis could not parse, also with `--only-analyses duplication`. The Node.js and MCP calls apply the config key in the same way. Before, `fallow duplication` exited 2 with the flag, and an audit with `--only-analyses duplication` accepted the flag and passed. A project that sets `failOnParseError: true` can now get exit code 1 from these runs. `gate_outcomes["parse-error"].files` names the files. A run that does not arm the gate does not change. No field and no `schema_version` changes.
- **SARIF fingerprints of escaped paths have their 3.x values again** (2026-12-27): `tools.fallow.fingerprint/v1` and `primaryLocationLineHash/v1` hash the same form of the path as fallow 3.x did. Versions 4.0.0 through 4.1.0 hashed the escaped `artifactLocation.uri`. The two values were then different for a path with a space, `#`, `%`, a non-ASCII character or another character that a URI escapes. After an upgrade from 3.x, GitHub code scanning keeps the alerts of such paths and their dismissals. After an upgrade from a version in the range 4.0.0 through 4.1.0, GitHub closes and opens the alerts of such paths one more time. `artifactLocation.uri` stays escaped. `fallowFinding/v1`, `fallowSecurity/v2` and the fingerprints of all other paths do not change.
- **`fallow setup agent status` reports a managed MCP entry as `stale` when its launcher is missing** (2026-12-26, [#7757](https://github.com/fallow-rs/fallow/issues/7757)): a fallow-managed MCP row in `surfaces[]` now moves from `installed` to `stale` when its registered launcher does not resolve in the current shell (`node_modules/.bin/fallow-mcp` for an `npx` entry, `PATH` for a bare command name, or an executable file for a path). `detail` names the cause, and `next_actions[]` adds `mcp-launcher-missing` (plus `mcp-launcher-missing-user` when both project and user scopes have missing launchers). JSON fields, enum values, `schema_version`, and exit code 0 do not change. Foreign entries stay `foreign`, and `status` does not execute launchers.
- **An unknown command word before `--version` or `--help` exits with code 2** (2026-12-26, [#7756](https://github.com/fallow-rs/fallow/issues/7756)): `fallow <word> --version` (`-V`, `-v`) and `fallow <word> --help` (`-h`) now fail with exit code 2 (`FALLOW_INVALID_CLI_ARGUMENTS` under `--format json`) when `<word>` is neither a known command nor an existing path. Earlier releases printed the root version or help and exited 0, so scripts probing commands such as `fallow mcp-server --version` on a standalone CLI build saw a false positive. `fallow --version`, `fallow --help`, and existing paths before `--version` or `--help` keep exit code 0.
- **Trusted `tsrs` type-aware runs can opt into TypeScript content mappers** (2026-12-26, [#7543](https://github.com/fallow-rs/fallow/issues/7543)): `--type-aware-run-external-code` and `FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE=1` forward `runExternalCode: true` to `tsrs` backend API instances. Execution stays disabled by default, cannot be enabled from repository config files or MCP tool parameters, and is ignored by non-`tsrs` backends. VS Code strips `FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE` in Restricted Mode and restarts the language server when Workspace Trust is granted. Commands that read type-aware settings exit with code 2 on an invalid value, `fallow doctor` reports it as a failed `type-aware` check, and commands that read no type-aware setting ignore it. Opted-in runs bypass the warm session pool and isolate audit base-snapshot cache keys. No wire protocol version or output schema changes.
- **Gate options exit with code 2 on commands that do not read them** (2026-12-26): `--ci`, `--fail-on-findings`, `--fail-on-stale-baseline` and `--fail-on-parse-error` now default to rejected. Earlier v4 releases accepted and ignored these flags on commands that did not reject them explicitly. Bare `fallow`, `dead-code`, `architecture`, `duplication`, `health` and `audit` accept all four flags. `security` accepts `--fail-on-findings` and `--ci`, and `report` accepts `--ci`. Other commands, such as `fix`, `flags` and `watch`, exit with code 2 when given one of these flags.
- **`fallow health --min-score` does not pass when a requested hotspot penalty misses full Git history** (2026-12-25): when `--min-score` runs with `--hotspots`, `--targets`, `--trend`, or `--save-snapshot`, the hotspot penalty can subtract up to 10 points from the health score. Without Git history or on a shallow clone, Fallow compares the limit against the score range from the lowest possible score to the measured score. If the measured score is below the limit, the gate fails with exit 1. If the lowest possible score is at or above the limit, the gate passes. Otherwise, `gate_outcomes["health-min-score"].status` is `skipped` and the run exits 2 (including with `--report-only`). Without Git history, JSON omits the optional fields `vital_signs.hotspot_count`, `vital_signs.hotspot_top_pct_count`, and `health_score.penalties.hotspots` instead of writing `0`. To fix a CI job that exits 2, fetch full history (`fetch-depth: 0` in GitHub Actions or `GIT_DEPTH: "0"` in GitLab CI), pass `--churn-file`, or remove the hotspot options from the `--min-score` command. No `schema_version` or `HEALTH_SCORE_FORMULA_VERSION` changes.
- **`fallow ci` GitHub commands read `GITHUB_API_URL` when `--api-url` is not set** (2026-12-25): `post-pr-comment`, `post-review`, `reconcile-review`, and `post-check-run` now select `--api-url`, then non-empty `GITHUB_API_URL`, then `https://api.github.com`. Before, they always fell back to `https://api.github.com` when `--api-url` was omitted. Pass `--api-url` explicitly to override `GITHUB_API_URL`.
- **Unknown non-empty values of `FALLOW_TELEMETRY` turn telemetry off** (2026-12-25): an empty or whitespace-only `FALLOW_TELEMETRY` value counts as unset, while any other value that is not an `on` or `inspect` alias (for example `no` or `none`) now sets telemetry to `off` instead of falling back to the user config file.
- **Angular suffix files are no longer automatic entry points** (2026-12-25): the Angular plugin previously marked files below any `src/app/` directory with known suffixes (`*.component.ts`, `*.module.ts`, `*.service.ts`, `*.guard.ts`, `*.pipe.ts`, `*.directive.ts`, `*.resolver.ts` and `*.interceptor.ts`) as entry points. Starting in v4.1, `angular.json`, `src/main.ts` and project imports decide which files are used. An existing Angular project can get new `unused-file`, `unused-export`, `unused-type` and `unused-class-member` findings and exit with code 1. A saved baseline does not hold these findings. Projects with legacy Angular string `loadChildren` routes (such as `./admin/admin.module#AdminModule`) or `@angular-architects/native-federation` `exposes` also need explicit `entry` globs. To restore the old behavior, add the suffix patterns to `entry` in the fallow config: `"entry": ["**/src/app/**/*.component.ts", "**/src/app/**/*.module.ts", "**/src/app/**/*.service.ts", "**/src/app/**/*.guard.ts", "**/src/app/**/*.pipe.ts", "**/src/app/**/*.directive.ts", "**/src/app/**/*.resolver.ts", "**/src/app/**/*.interceptor.ts"]`. No output field changes, and no `schema_version` moves.
- **The review brief and the decision surface of the typed routes read the changed manifests as the CLI does** (2026-12-24): this applies to `audit` with the kind `brief` or `decision-surface` of the MCP server, to the brief of the Node API, and to both in the Rust API. The dependency and workspace entries of `deltas`, and the dependency decisions, leave out a manifest outside the workspace selection and a manifest that `ignoreWorkspaces` names. A new manifest that Git pairs with another kind of file, such as a template, now counts as new. On all routes and in the CLI, a merge of the base branch that has no commit yet adds no dependency or workspace entry of the base branch to `deltas`, `decisions` and `workspace_changes`. No verdict, exit code, field or `schema_version` changes.
- **`fallow audit` compares with the merge base of a named base ref** (2026-12-24): `--base`, `--changed-since` and `FALLOW_AUDIT_BASE` gave the changed files from the merge base, but the base findings from the tip of the ref. Both now come from the merge base of the ref and `HEAD`. When the base branch moved after the fork, `introduced`, `attribution`, `verdict`, the exit code, `deltas` and `decisions` can change. A finding that the base branch removed is now inherited. A finding that the branch and the base branch both added is now introduced. During a merge that has no commit yet, a code finding that the merge brings in from the base branch stays inherited. The diff-risk rules and the weakening signals still count that merge as part of the change, as before. `fallow security --gate newly-reachable --changed-since <ref>` follows the same rules. Without a merge base, for example in a shallow clone, this gate still compares with the ref itself, and a warning on stderr names the commit. `base_ref` keeps the ref as typed. No field and no `schema_version` changes. To compare with the tip, merge the base branch into your branch first.
- **`fallow audit --ci` does not fail on a complexity finding in a test file** (2026-12-24): a finding with `gate_exemption: "test-file"` no longer counts for `--fail-on-findings`, `--ci` and `audit.failOnFindings`. v4.0.0 exited 1 for a change with only such a finding. The verdict stays `warn`. To gate these findings, pass `--gate-test-files` or set `audit.gateTestFiles`.
- **A request or parameter-object read behind optional chaining gives a candidate** (2026-12-23, [#7334](https://github.com/fallow-rs/fallow/issues/7334)): `fallow security` reads `req.query?.cmd`, `req?.query.cmd`, `opts.input?.cmd` and `opts?.input?.cmd` as it reads their plain forms. v4.0.0-rc.1 did not know these sources, so its default report had no candidate for such a sink. This applies to `query`, `params` and `body` of `req`, `request`, `ctx`, `context` and `event`, to `url`, `originalUrl` and `headers` of `req` and `request`, and to the `input` property of active tRPC and oRPC handler parameter objects. A CI run with `--gate new` can report the new candidates. No field, category id or `schema_version` changes.
- **`fallow duplication` reports the files that it cannot read or parse** (2026-12-23): `workspace_diagnostics[]` and stderr now carry `source-read-failure`, `source-parse-degraded` and `source-nesting-too-deep`, with the same counts as `dead-code`. An error in markup or styles that hides no code from the comparison gives no entry. This includes a bare run and an audit with `--only-analyses duplication`, and the Node.js and MCP calls. The exit code changes only when `failOnParseError` or `--fail-on-parse-error` arms the `parse-error` gate. A job that fails on an entry with `degrades_analysis: true` can now fail.
- **`full_run_reasons[].reason` of `fallow project info --affected-tests` has the new value `test-alias`** (2026-12-22, [#7122](https://github.com/fallow-rs/fallow/issues/7122)): a changed file that only a test alias of the runner config names had the reason `setup-file`. It now has `test-alias`. The full run stays required, and a file that is also a setup file keeps `setup-file`. A script that compares the reason with `setup-file` must also accept `test-alias`.
- **A code lens of `fallow-lsp` carries a VS Code command only for a client that lists it** (2026-12-22, [#7120](https://github.com/fallow-rs/fallow/issues/7120)): the client lists `fallow.showReferences` and `fallow.noop` in `capabilities.experimental.commands.commands` of `initialize`. Other clients get the same lens title with an empty command. An older VS Code extension with a newer server shows the lens without its click action. Update the extension to restore the action.

## Notable behavior changes within v3

**V3 schema history**. The following versions and paths apply to v3 only.
See the [CLI interface](#cli-interface) for the v4 reports.

- V3 `doctor` moved to schema 2 for the `dependencies`, `cache` and `graph-cache` checks.
  The later `mutation-runner` check kept schema 2.
- V3 `hooks status` added `codex_gate` without a schema version.
  V3 `agent install`, `agent uninstall` and `agent status` added rows for
  `.codex/hooks.json` and `.codex/hooks/fallow-gate.sh` under schema 2.
  The `AGENTS.md` row used the detail `routing block`.
  `--user` wrote `~/.codex/hooks.json` instead of a `user_scope_unsupported` step.
- V3 added `opencode`, `gemini` and `copilot` to the required `evidence[].harness` enum.
  This moved all three agent reports from schema 2 to schema 3.
- **V3 agent gate status**. Schema 2 changed how `agent status` classified installed gates.
  It kept the fields, types and `state` values. The install and uninstall reports
  shared the version number and had no other change.
  Status reported `stale` instead of `installed` for older gate scripts and missing prerequisites.
  The `detail` field gave the reason and `next_actions[]` gave the remedy.
  - `gate-requires-jq` identified a script that exited 0 without `jq`.
    Claude Code did not show its stderr warning.
  - `gate-path-version` identified a missing `node_modules/.bin/fallow`.
    The script used the version on `PATH` instead.
  - For `fallow-gate-json-v1`, `gate-json-reader` meant that neither a current Fallow binary nor `jq` was available.
    `gate-reader-unverified` identified a possible reader that required project code to verify.
  - `gate-script-refresh` identified a script that differed from the managed template.
    The comparison ignored the installer version and `GATE_STRICT` lines but included CRLF differences.
- A v3 `agent install` preview with planned writes put `agent-install-apply` first in `next_actions[]`.
  Its command kept the options that affected the plan and omitted `--dry-run`.
  For stale or foreign files in the home directory, `agent status` offered
  `agent-install-user` and `agent-install-user-force` separately from
  `agent-install` and `agent-install-force`.

These are documented for the rare CI script that depended on the old behavior. None require a config migration, except the two glob entries that follow (a single `*` within one path segment). These two ship in a minor release because, for the entry, ignore and suppression fields, the old rule only gave fewer findings, and fallow prints a warning for each affected pattern.

- **`dev-dependencies-in-production` skips projects whose framework plugin proves self-contained production output** (2026-12-15, [#6654](https://github.com/fallow-rs/fallow/issues/6654)): private packages whose framework plugin proves that production builds bundle or trace `devDependencies` no longer report `dev-dependencies-in-production`. This covers SvelteKit applications (without `@sveltejs/package`), Nuxt applications (excluding `@nuxt/kit` module-authoring projects), Nitro applications, Next.js static exports (`output: "export"`), Astro static builds without a server adapter, and pure client Vite SPAs without `build.lib`, `build.ssr`, `ssr`, externalized packages, non-client `environments`, or server start scripts. Published packages (`private` absent or `false`), Next.js without `output: "export"`, Astro SSR or adapter builds, plain Node servers, and projects whose package scripts or Dockerfiles run a production-only install (`--prod`, `--production`, `--omit=dev`) keep all findings. Affected bundled applications report fewer `dev-dependencies-in-production` findings, and no schema version changes.

- **`fallow health --fail-on-stale-threshold-override` and `health.failOnStaleThresholdOverride` add an opt-in gate for out-of-date threshold overrides** (2026-12-13, [#6347](https://github.com/fallow-rs/fallow/issues/6347)): the new flag and config key arm a new `gate_outcomes["stale-threshold-override"]` entry on the `health` envelope. At level `no-match` (a bare flag, or the key set to `true` or `"no-match"`), the gate fails when a `thresholdOverrides` entry matches no analyzed file or function. At level `stale`, the gate also fails when the ceilings of an entry for one threshold dimension change no result on every unit that the entry matches. An `insufficient` row never fails the gate. An entry whose file globs match a file with parse errors is not judged, and stderr says so, because the parse errors can drop the units that the entry names. The entry has `observed` (the number of failing entries), `threshold` zero, and `threshold_label` (the level). The rows of each entry stay in `threshold_overrides[]`, also under `--score`, which leaves those rows out of the report but still judges them. A run that analyzes part of the project (`--changed-since`, `--workspace`, a diff, or production mode) reports the entry as `skipped` with `enforced: false`. `health --report-only` publishes the verdict with `enforced: false`. An enforced failure exits 1 in every output format, and the stderr lines print also under `--quiet`. `--no-fail-on-stale-threshold-override` turns off the config key for one run. Inline `fallow-override-threshold-next-line` comments are not checked. The bare `fallow` run and `fallow audit` do not apply the gate. The GitHub Action and the GitLab template fail the job on an enforced failure, because the entry exists only when the flag or the config key armed it. Without the flag and the key, the envelope and the exit code do not change. An older binary rejects the key with exit 2, so a project that sets it should also set `minimumVersion`. No `schema_version` moves: the gate name joins an open key set. One report change ships with it: with `maxCrap: 0`, a `maxCrap`-only entry no longer gets a `no_match` row, because the run did not check the CRAP dimension.
- **`fallow health --crap-coverage measured` and `--fail-on-unmatched-coverage` act on functions that the coverage map does not match** (2026-12-13, [#6346](https://github.com/fallow-rs/fallow/issues/6346)): both are opt-in. The config keys are `health.crapCoverage` (`estimate` or `measured`, default `estimate`) and `health.failOnUnmatchedCoverage`. With a coverage map and `measured`, a function that the map does not match gets no CRAP finding, and `summary.crap_coverage` is `measured`. The health JSON gets the optional top-level array `crap_unmatched`, present when a map is loaded and `measured` or the gate is active. Each entry has `path`, `name`, `line`, `col`, `cyclomatic`, `estimated_crap` and `reason` (`file_not_in_map`, `function_not_in_map` or `template_inherited`). The new `gate_outcomes["health-unmatched-coverage"]` entry counts the entries except `template_inherited` in `observed`, with `threshold` zero. Without a coverage map, the gate fails with no `observed`. Only `fallow health` reads the gate key. `fallow audit` ignores both keys. The default output does not change.
- **A transitive client-server leak has a `stable_group_id`** (2026-12-10, [#6096](https://github.com/fallow-rs/fallow/issues/6096)): a `client-server-leak` or `server-only-import` candidate that reaches the sink through a shared module has the new optional field `stable_group_id` (`secg1:<16 hex digits>`). Candidates of several client files that share that module have the same value. `fallow security survivors` accepts the group id as a verdict `finding_id`, and the verdict applies to each candidate of the group without a verdict of its own. A file-level `security-client-server-leak` suppression in the shared module now removes the candidates of every client file that reaches the leak through it. Before, only a comment in each client file worked, so such a project now reports fewer candidates. These candidates also get a second `suppress-file` action. The `finding_id`, the `stable_finding_id`, the SARIF fingerprints and the rule ids do not change, so stored verdicts stay valid. The field is additive optional, so no `schema_version` moves.
- **`fallow audit --fail-on-weakening` and `audit.failOnWeakening` add an opt-in guardrail-weakening gate** (2026-12-09, [#6070](https://github.com/fallow-rs/fallow/issues/6070)): the new flag and config key arm a new `gate_outcomes["guardrail-weakening"]` entry on the `audit` envelope. The gate fails when the change gives a weakening signal of an armed kind: `test-weakened`, `threshold-lowered`, `suppression-added` or `security-check-removed`. These are the kinds of the review brief `weakening` signals. `true`, a bare `--fail-on-weakening` or `--fail-on-weakening=all` arms every kind, and a list (`--fail-on-weakening=test-weakened,threshold-lowered`) arms only the listed kinds. The entry has `observed` (the number of signals of the armed kinds), `threshold` zero, and `threshold_label` (`all` or the armed kinds, comma-separated). An enforced failure exits 1 in every output format, and the stderr gate lines print also under `--quiet`. The audit `verdict` does not include this gate: an armed audit can report `verdict: "warn"` and still exit 1. The review brief and the walkthrough views never apply the gate. `--no-fail-on-weakening` turns off the config key for one run. The GitHub Action and the GitLab template fail the job on an enforced failure, because the entry exists only when the flag or the config key armed it. The security scan reads the base text at the merge base, and a renamed file reads it from its old path. When the scan stops before it compares every selected file (a git read error), the armed gate fails and says so on stderr. The gate reads the findings of the `weakened-tests` and `added-suppression` rules, so a rule set to `off` gives no signal for its kinds. A change can edit `audit.failOnWeakening` in its own config, so a CI job that must keep the gate on passes `--fail-on-weakening` on the command line. The typed programmatic API does not apply the gate. Without the flag and the key, the envelope and the exit code do not change. An older binary rejects the `audit.failOnWeakening` key with exit 2, so a project that sets it should also set `minimumVersion`. No `schema_version` moves: the gate name joins an open key set.
- **`trusted-file-edited` weakening kind** ([#6069](https://github.com/fallow-rs/fallow/issues/6069)): the review brief `weakening[]` signals and the `guardrail-weakening` gate gain the kind `trusted-file-edited`. A signal names a changed file that the `allowedFiles` of an enabled proof producer rule match. `audit.failOnWeakening: true`, a bare `--fail-on-weakening` and `--fail-on-weakening=all` now also fail on this kind. List the other kinds to keep the earlier gate. Adding the value to the required `kind` enum of a weakening signal bumps `REVIEW_BRIEF_SCHEMA_VERSION` from 17 to 18. `AUDIT_SCHEMA_VERSION` stays unchanged. Older fallow versions reject `trusted-file-edited` in `audit.failOnWeakening`.
- **Policy records for `boundaries`, `bannedDependencies` and `rulePacks`** (2026-12-12, [#6139](https://github.com/fallow-rs/fallow/issues/6139)): `fallow audit` adds `policy_changes` records with the keys `boundaries`, `bannedDependencies` and `rulePacks`, and, for a loss that a policy severity causes, `rules` and `overrides`. A `relaxed` record of these keys has the new optional object `witness` with `rule`, `path`, `line`, `col`, `detail`, `base_severity`, `head_severity` (`null` when the head policy allows the site) and `sites`. The other records omit `witness`. The field and the key values are additive, so `AUDIT_SCHEMA_VERSION` and `REVIEW_BRIEF_SCHEMA_VERSION` stay unchanged. A consumer that matches `key` against the four earlier values must accept the five new values.
- **`policy-relaxed` weakening kind and `policy_changes` records** (2026-12-12, [#6135](https://github.com/fallow-rs/fallow/issues/6135)): `fallow audit` compares `audit.failOnWeakening`, `audit.gate`, `audit.failOnWarnings` and the `sealed` flag of each config source between the base and the head config chain. The audit JSON gets the optional top-level array `policy_changes`. Each record has `key`, `base_path`, `head_path`, `before`, `after`, `base_known`, `head_known`, `classification` (`relaxed`, `edited` or `unknown`) and `evidence`. A `relaxed` record gives a `policy-relaxed` signal in the review brief `weakening[]` list and in the `guardrail-weakening` gate. An armed `policy-relaxed` gate also fails on an `unknown` record. `audit.failOnWeakening: true`, a bare `--fail-on-weakening` and `--fail-on-weakening=all` now also arm this kind. List the other kinds to keep the earlier gate. Adding the value to the required `kind` enum of a weakening signal bumps `REVIEW_BRIEF_SCHEMA_VERSION` from 18 to 19. The `policy_changes` array is additive optional, so `AUDIT_SCHEMA_VERSION` stays unchanged. Older fallow versions reject `policy-relaxed` in `audit.failOnWeakening`.
- **The MCP server confines the `root` of a tool call** (2026-12-08, [#5967](https://github.com/fallow-rs/fallow/issues/5967)): the server accepts a `root` only inside a `file://` root that the MCP client declares in `roots/list`, or inside the working directory of the server when the client declares no root. Before, a call could name any directory that the user can read or write, and `fix_apply` or a baseline save then changed files there. A call with another `root` now fails with `code: FALLOW_MCP_ROOT_OUTSIDE_SCOPE` and `exit_code: 2`. A call without `root` uses the server working directory and gets the same check. When the client declares roots but the server cannot read them, the call fails with `code: FALLOW_MCP_CLIENT_ROOTS_UNAVAILABLE`. On protocol `2026-07-28`, the first call of a tool with a `root` can return `input_required` with a `roots/list` request. `FALLOW_MCP_ALLOW_ANY_ROOT=1` restores the old root behavior. A `save_baseline`, `save_regression_baseline` or `save_snapshot` path that names an existing file that fallow did not save fails with `code: FALLOW_MCP_SAVE_TARGET_NOT_FALLOW`. A new path is accepted. An empty file is refused.
- **`fallow audit --gate-test-files` and `--no-gate-test-files` override `audit.gateTestFiles`** (2026-12-07, [#5955](https://github.com/fallow-rs/fallow/issues/5955)): the new flag pair sets the test-file gate for one run. The flag wins over the config key. The MCP `audit` tool has a `gate_test_files` parameter that maps to the same flags. Without a flag, the config key decides, and the default does not change. An older binary rejects the flags with exit 2.
- **`audit.gateTestFiles` gates complexity findings in test files** (2026-12-07, [#5955](https://github.com/fallow-rs/fallow/issues/5955)): the new opt-in config key turns off the `test-file` gate exemption of `fallow audit`. With `audit.gateTestFiles: true`, a complexity finding in a test file has no `gate_exemption`, and the gate rules for findings in other files apply to it. An introduced finding can then fail the verdict with exit code 1. The typed `AuditOptions` of the programmatic API has a `gate_test_files` field, and the MCP typed route reads the config key. Without the key, nothing changes. An older binary rejects the key with exit 2, so a project that sets it should also set `minimumVersion`.
- **The Node binding, the programmatic API and the MCP typed route apply the `baselines` config section** (2026-12-05, [#5725](https://github.com/fallow-rs/fallow/issues/5725)): `detectDeadCode`, `detectArchitecture`, `detectCircularDependencies`, `detectBoundaryViolations`, `detectDuplication`, `computeComplexity` and `computeHealth` hide the findings of the baseline file that `baselines.deadCode`, `baselines.health` or `baselines.duplication` names, as the CLI does. `fallow_api::run_audit` and the MCP `audit` tool also read the `audit.*Baseline` keys, with `source: "audit_config"`. Before, these runners failed with `FALLOW_CONFIG_BASELINE_UNSUPPORTED` or `FALLOW_AUDIT_BASELINE_UNSUPPORTED`, and the MCP tools ran the CLI instead. Both codes are gone. The output has `baseline_staleness` with `source: "config"`, and the dead-code output also has `baseline`. A key that names a missing file fails with `FALLOW_CONFIG_BASELINE_MISSING`, also on an audit with no changed files, as on the CLI. The new option `noBaseline: true` turns the section off for one call. The MCP tools of a project with a `baselines` section now answer on the typed route. That route writes no `gate_outcomes`, so their output no longer carries the `stale-baseline` gate entry; read `baseline_staleness.gate_trips` instead.
- **`fallow audit --fail-on-warnings` and `audit.failOnWarnings` fail the verdict on a counted `warn` finding** (2026-12-04, [#5763](https://github.com/fallow-rs/fallow/issues/5763)): the new opt-in flag and config key turn an audit `warn` verdict into `fail` when a `warn` dead-code, complexity or clone-group finding counts under the active gate. The run then exits 1, the JSON `verdict` is `fail`, and `gate_outcomes["audit-verdict"].status` is `fail`. The GitHub Action and the GitLab template gate on `verdict`, so they fail the job. Each finding keeps its configured `effective_severity`, and the SARIF levels do not change. Diff-risk findings, worsened complexity findings that the gate does not count, and advisory component-health warnings (the `ERROR_ONLY_RESULT_KEYS` collections) keep the verdict at `warn`. `--no-fail-on-warnings` overrides the config key for one run, and the MCP `audit` tool has a `fail_on_warnings` parameter. The typed `AuditOptions` of the programmatic API has a `fail_on_warnings` field. Without the flag and the key, nothing changes. An older binary rejects the `audit.failOnWarnings` key with exit 2, so a project that sets it should also set `minimumVersion`.
- **The GitHub Action and the GitLab template read the `baselines` config section** (2026-12-04, [#5726](https://github.com/fallow-rs/fallow/issues/5726)): without a baseline input, the action and the template read the section with `fallow config show` before the run. A job that sets `fail-on-stale-baseline: true` (or `FALLOW_FAIL_ON_STALE_BASELINE: "true"`) and names its baseline only in the config now runs and judges that baseline, where it exited 2 before. When `fallow config show` fails in such a job, the job still exits 2, and the error names the cause. The `baseline-path` output of the action names the config path, relative to the workspace, when the config gives the baseline. Before, it was empty there. On a pull request, a change of the config file now turns off the auto changed-since scope for a dead-code baseline from the config too. The combined run now reports and gates the `health` and `duplication` baselines that the envelope shows as loaded, also when no input names them. No output field and no `schema_version` changes.
- **`fallow mutation` adds the byte span of each function** (2026-12-04, [#5026](https://github.com/fallow-rs/fallow/issues/5026)): each entry of `functions[]` in the `mutation` report has the new optional field `span`, and each entry of `mutants[]` in the report and in `--plan` output has the new optional field `function_span`. Both are the byte span of the function, and both are absent for code outside each function. Two callbacks on one line have the same path, name and first line, and the span tells them apart. `--recheck` and `--verdicts` use it to find the entry of a mutant. The `mutation` `schema_version` stays `"2"`.
- **`mirrored_directories[]` lists only directory pairs whose same-named files are mostly copies** (2026-12-04, [#5271](https://github.com/fallow-rs/fallow/issues/5271)): `fallow duplication` counts a same-named file only when clone instances cover at least 80% of its code lines in both directories. Blank lines, comment-only lines and import lines are not code lines. A pair needs at least 3 such files. `shared_files` and `total_lines` cover only these files. Pairs whose files share only some code no longer appear. `--top` keeps the pairs of the measured corpus. The human output shows the same pairs as the JSON output. The fields and their types do not change, so no `schema_version` moves.
- **A `server-only-import` candidate sets `candidate.sink.callee` to the server-only specifier** (2026-11-30, [#5586](https://github.com/fallow-rs/fallow/issues/5586)): `fallow security --format json` now fills `candidate.sink.callee` of a `server-only-import` candidate with the specifier of the first server-only import, for example `"node:fs"`, `"server-only"` or `"next/headers"`. For a transitive candidate, the import is in the module of the `sink` trace hop. Before, the field was absent. The field was already optional and already carries a value for other categories, so the type does not change and `schema_version` does not change. A React Router `.server` sink and the secret-leak `client-server-leak` candidate still have no `callee`. The `evidence` text names the same specifier instead of a generic list of server-only modules. `finding_id`, `stable_finding_id`, the rule ids and the SARIF fingerprints do not change, because no id hashes `callee` for this rule.
- **`fallow duplication` reports a `code-duplication` suppression that hides no clone** (2026-11-30, [#5406](https://github.com/fallow-rs/fallow/issues/5406)): a `fallow-ignore-next-line`, `fallow-ignore-file` or `fallow-ignore-start` marker that names `code-duplication` and hides no clone is a stale suppression. The duplication payload has a new optional array `stale_suppressions`, with the shape of the dead-code `stale_suppressions` entries. The array is in the `duplication` envelope, the `duplication` section of the bare run and the `duplication` section of `fallow audit`. The `stale-suppression` rule sets the severity, and `off` removes the array. A stale marker at `error` severity, or any stale marker under `--fail-on-findings`, fails `fallow duplication` and the bare run with exit code 1, through the `error-severity-findings` gate. `fallow audit` lists the markers of the changed files and does not gate on them. A marker counts as used when a clone would be reported at its place without the markers, before `ignoredClones`, `minOccurrences` and the baseline. A project with a stale marker and `--fail-on-findings` now fails where it passed before: remove the marker, or set `stale-suppressions` to `warn` without the flag.
- **No `.ignore` rules from above a repository top level, and audit snapshots in a directory of the user** (2026-11-28): a walk inside a Git repository or worktree no longer applies the `.ignore` files of the directories above the repository top level. Git already applies no `.gitignore` from above a repository, and the `ignore` crate stopped only those. The ignore files between the root and the top level, the global excludes file of Git and their order of precedence do not change: a `.ignore` match still wins over a `.gitignore` match at any level. A root inside a nested repository no longer gets the `.ignore` files of the outer repository, because they are above its top level. A walk outside a repository is unchanged. In an audit base snapshot, the lookups of `node_modules`, `package.json`, `tsconfig.json`, Yarn PnP files, lockfiles and workspace roots stop at the snapshot root. A project that hid files with a `.ignore` above its checkout can show more files and findings. On Unix, `fallow audit` now keeps its base snapshots and the `--staged` tree in `fallow-audit-snapshots-<euid>` in the temp dir, with mode 0700, not directly in the temp dir. A link, a non-directory, a directory of another user, or a directory with group or other access at that path stops the audit with exit code 2 and a warning. The cache sweep, `fallow audit-cache prune` and `fallow audit-cache remove` also visit the snapshots that earlier versions left in the temp dir. The JSON of `audit-cache prune` keeps the temp dir as `scan_root`. Windows keeps the snapshots in the temp dir.
- **Compact output for dependency and duplicate-export findings includes a path and a line** (2026-11-27, [#5017](https://github.com/fallow-rs/fallow/issues/5017)): the compact lines of `unused-dep`, `unused-devdep`, `unused-optionaldep`, `type-only-dep`, `test-only-dep` and `dev-dep-in-prod` now have the form `<tag>:<path>:<line>:<package>`. The path is the root-relative `package.json` that declares the package, which is the workspace `package.json` for a workspace package. An `unlisted-dep` line names an import site, and a `duplicate-export` line names one export location. These two rules write one line for each location, as SARIF and CodeClimate do, so a script that counts lines can get more lines. Before, each line had the form `<tag>:<subject>`. A script that splits on `:` now finds the package or export name in field 4, not in field 2. To count the `unlisted-dep` or `duplicate-export` findings as before, select the lines of the rule and use `cut -d: -f4 | sort -u`, because each of these rules gives one finding for each name. Field 4 of an `unused-*` line can end in the `,caveat=...` suffix, as field 2 did before; `cut -d, -f1` removes it.
- **`unused-type` reports a type that only a same-file signature uses, when nothing needs its export** (2026-11-27, [#5280](https://github.com/fallow-rs/fallow/issues/5280)): an exported type that no file imports, and that only the signature of a live export in the same file uses, is now an `unused-type` finding. Fallow keeps the old result (no finding) when the `private-type-leak` rule is on for the file, or when the project of the file emits declarations: one config in the nearest folder with a `tsconfig*.json` sets `declaration` or `composite` without `noEmit`, or the nearest `package.json` names a `.d.ts` file in `types`, `typings`, `typesVersions` or a `types` export condition. A project that emits no declarations can get new findings and exit with code 1, and a saved baseline does not hold them. To keep the old result, set `ignoreExportsUsedInFile` to `{ "type": true, "interface": true }`; this also hides a type that only a function body of the same file uses. The export trace (`fallow dead-code --trace <file>:<export> --format json`) has the new optional field `kept_by_signature` with `backers` and `reason` (`{"kind": "private_type_leak"}` or `{"kind": "declaration_emit", "config": "<root-relative path>"}`). The field is present only when the export has no consumer and a same-file signature keeps it; then `is_used` stays `false`, as with `kept_by_tag`, and the export must not be removed. No `schema_version` moves.
- **`fallow fix` names the diagnostics that hold back a fix, and `fallow project workspaces` reports the source walk** (2026-11-25, [#5127](https://github.com/fallow-rs/fallow/issues/5127)): the `fallow fix --format json` envelope has a new optional top-level array `incomplete_analysis_diagnostics`. Each entry has the fields of a `workspace_diagnostics[]` entry and an `action` string. The array is present only when an entry has `skip_reason: "low_confidence_incomplete_analysis"`. The `help` of such an entry now names a path and an action in place of a fixed text. Gate on `skip_reason`, not on the `help` text. `fallow project workspaces --format json` and `fallow project workspaces --format json` now run the source file walk, so `workspace_diagnostics[]` can also carry the walk kinds (`skipped-source-dotdir`, `skipped-large-file`, `skipped-minified-file`, `node-modules-missing`, `excluded-by-default-ignore`, `no-source-files-analyzed`), as bare `fallow project info` already did. No kind is new and no `schema_version` moves. The human header of that block is now `N discovery diagnostics:`.
- **`fallow fix` does not write through a config link out of the project** (2026-11-25): when the fallow config file is a symbolic link that resolves outside the project scope base (the git top level of the root), the duplicate-export config-add path does not edit the target and does not replace the link. The `add_ignore_exports` entry is `skipped: true` with the new `skip_reason: "config_link_outside_scope"`, and the human output names the link. A config link whose target stays inside the scope base, for example a package config that links to a shared file at the repository root, is edited as before. Additive: a consumer that treats an unknown `skip_reason` as a failure must add this value.
- **The function inventory lists component functions** (2026-12-21): `fallow coverage upload-inventory` now also uploads the functions of each inline `<script>` block of a `.vue` or `.svelte` file, and of the frontmatter of an `.astro` file. Before, it skipped these files. Each entry has the shape of a JavaScript or TypeScript entry, with the line in the component file, so the upload schema does not change. A project with components uploads more functions. Until its build reports runtime coverage for them, Fallow Cloud shows these functions as untracked. `fallow coverage analyze` and the `cloud` section of `fallow inspect` use the same list. `caller_count` of a function can rise, because a component now counts as a production importer. `caller_count` of a function in a component now counts the files that import that function, not each file that imports the component. `--exclude-paths` keeps component files out of the upload.
- **Export traces credit the default of a component file** (2026-11-24, [#5172](https://github.com/fallow-rs/fallow/issues/5172)): `--trace FILE:default` for a `.vue`, `.svelte` or `.astro` file without an explicit `export default` now lists each reachable file that imports the component by its default (also `{ default as X }`) or by a namespace import in `direct_references`. When the component file is reachable, `is_used` is now `true`, also without a default importer, because dead-code reports an unused component as an unused file and never as an unused export. Before, such a trace gave `is_used: false` and "No references found", although the analysis did not report the export. An unreachable component file keeps `is_used: false`. The fields and `schema_version` do not change.
- **`keepExportTags` selects the JSDoc tags that keep an export** (2026-11-23, [#5081](https://github.com/fallow-rs/fallow/issues/5081)): the new optional config key lists the visibility tags that keep an export out of `unused-export`. The default is `["public", "internal", "alpha", "beta"]`, so no project gets new findings. With `["public"]`, an `@internal`, `@alpha` or `@beta` export is checked like an untagged export, and a tagged re-export no longer credits its source. The export trace (`fallow dead-code --trace <file>:<export> --format json`) has the new optional field `kept_by_tag`, which names the tag that keeps an export with no consumer. The field is absent in all other cases. The graph cache mode hash includes the key, so one run after a change of the key builds the graph again.
- **Fixture files that a test imports by name report unused exports** (2026-11-23, [#5082](https://github.com/fallow-rs/fallow/issues/5082)): the Vitest, Jest and Playwright plugins make each file below `fixtures/` or `__fixtures__/` an entry point, and fallow did not check the exports of an entry point. Now, when a module outside the fixture directories imports a name from such a file, fallow checks its exports like those of any other module and reports each export that no file imports as `unused-export` or `unused-type`. A fixture file that a checked fixture file imports by name is checked too. The file stays an entry point, so it never becomes an unused file. These fixture files keep the old behavior: a file that no module imports by name (input data that a test loads by path), a file that a dynamic import, an import pattern or `require()` loads, a file that only a side-effect import loads, a file of a fixture that has its own `package.json`, and a file that another entry rule also matches. The default export of a checked fixture file stays used, because a tool can load the file by path. A project can get new findings and exit with code 1, and a saved baseline does not hold them. `fallow fix` does not remove such an export, because it withholds removals below `fixtures/`. To keep a name: import it, remove the `export` keyword, or add `// fallow-ignore-next-line unused-export`. No output field changes, and no `schema_version` moves. The graph cache version changes, so the first run after the upgrade builds the graph again.
- **`plugin-check` evaluates an external plugin in each package that runs it** (2026-11-22): `fallow config plugins` pooled the dependencies of all packages and checked `manifestEntries` only at the project root. Now it checks the root and each workspace as the analysis does: with the dependencies of that package (plus each root dependency that a workspace script calls), from the folder of that package, and only for a package whose `package.json` loads. Each plugin object has a new `active_in` array that lists the packages that activate the plugin (`.` is the root), and each item of `manifest_rules` has a new `package` field. `active` is true when at least one package activates the plugin. Every path in a rule (`manifests_matched`, `matched[].path`, `seeded[].path` and the `manifest` and `entry` slots of a warning) stays relative to the project root, so a rule of a workspace now names paths such as `packages/app/routes.json`. A single-package project gets `active_in: ["."]` and `package: "."`. A project without a root `package.json` no longer reports a plugin as active at the root. The `schema_version` stays `"1"`, because the fields are additive.
- **`includeEntryExports` checks the members of an export that an entry file declares** (2026-11-21, [#4990](https://github.com/fallow-rs/fallow/issues/4990)): with `includeEntryExports` on, fallow checked the exports of an entry file, but not the enum members, class members and namespace members of those exports. Now it checks them, as it does for a file that is not an entry file. A project that sets the option can get new `unused-enum-member`, `unused-class-member`, `unused-protected-class-member` and `unused-namespace-member` findings and exit with code 1, and a saved baseline does not hold them. The option applies to each entry file that it covers, also in a package that is not private. `publicPackages` now also removes the `unused-namespace-member` findings on the public surface of a package, as it does for enum and class members. To keep a member: add a use, list the package in `publicPackages`, or add `// fallow-ignore-next-line` with the rule name. Without the option, only the `publicPackages` change applies: a namespace member on the public surface of such a package is no longer reported. No output field changes, and no `schema_version` moves.
- **`export * as Name` credits only the members that a consumer reads** (2026-11-22, [#5053](https://github.com/fallow-rs/fallow/issues/5053)): with `includeEntryExports` on, an `export * as Name from './a'` line of an entry file credited every export of `./a`, also when no consumer read it through `Name`. A named re-export of such a namespace in the entry file did the same. Now the namespace credits only the members that a consumer reads, as for `import * as Name`. Fallow follows a nested chain (`Name.Inner.member`), a read through `import * as Root` (`Root.Name.member`), and a consumer in the same package. A namespace that the code hands on as a value, spreads, or reads with a computed key still credits every export of its module and of its nested namespaces. Fallow reports each other export as `unused-export` or `unused-type` at its declaration. An `ignoreExports` rule for the entry file that covers `Name` credits every export behind `Name`. An entry file that a dynamic `import()`, an import pattern or a `require()` loads also keeps the old behavior, because fallow does not follow the member reads of that module object. Without the option, an entry file keeps the old behavior. In a module that is not an entry file, a nested chain and a namespace that the code hands on as a value now credit the members they read, so some false `unused-export` findings go away. A project can get new findings and exit with code 1, and a saved baseline does not hold them. No output field changes, and no `schema_version` moves. The graph cache version changes, so the first run after the upgrade builds the graph again.
- **`includeEntryExports` checks the names behind an `export *` of an entry file** (2026-11-21, [#4986](https://github.com/fallow-rs/fallow/issues/4986)): with `includeEntryExports` on, an `export * from './a'` line of an entry file credited every export of `./a`, so fallow never reported them. Now such a line credits only the names that an importer uses. Fallow reports each other name as `unused-export` or `unused-type` at its declaration in the source file, also through a chain of `export *` lines and for a subpath entry of a package `exports` map. A project that sets the option can get new findings and exit with code 1, and a saved baseline does not hold them. To keep a name: add an importer, list the package in `publicPackages`, mark the declaration `/** @public */`, or add an `ignoreExports` rule for the source file. An `ignoreExports` rule for the entry file with `"exports": ["*"]` credits every export of that file and each name behind its `export *` lines. Without the option, nothing changes. No output field changes, and no `schema_version` moves. The graph cache version changes, so the first run after the upgrade builds the graph again.
- **The regression flags exit 2 on a command without a regression baseline** (2026-11-21): `--save-regression-baseline`, `--regression-baseline`, `--fail-on-regression` and a non-default `--tolerance` were accepted by `duplication`, `health`, `audit`, a bare run without dead-code and the other commands with no regression baseline. Those runs exited 0 and saved or compared nothing. They now exit 2 with a message that names the flag and the commands that support it. A CI script that passed one of these flags to such a command gated nothing before; remove the flag, or move it to a command that has a regression baseline.
- **The `stable_finding_id` of a direct client-server leak hashes the env secret names** (2026-11-21, [#4953](https://github.com/fallow-rs/fallow/issues/4953)): a direct `client-server-leak` candidate is a client file that reads a non-public env secret itself. Its `stable_finding_id` now hashes the sorted, deduplicated names of the env secrets that the file reads, as for a transitive candidate. Before, the id hashed only the file path, so a verdict for one secret also covered a secret that a later edit added. The id of each direct candidate changes once. A verdict for an old id makes `fallow security survivors` exit with code 2, so save the candidates and the verdicts again. The `sec1` prefix does not change: the documented hash input is the same, and only this one case did not follow it. The `finding_id`, the SARIF fingerprints, the `server-only-import` category and the other categories do not change. No cache version changes, because no cache stores a stable id.
- **Ownership reads one identity per contributor** (2026-11-21): the churn history reads the mailmap-resolved author email (`%aE`). The churn cache moves to version 11 and stores a hash of the top-level `.mailmap` file. A version 10 cache is rejected and rebuilt once, and again after an edit of `.mailmap`. In a repository whose mailmap joins emails, `contributor_count`, `bus_factor` and `share` can change. In the `handle` email mode, a plus tag stays in the identifier (`john+github`). Only a GitHub noreply address `12345+name@users.noreply.github.com` gives `name`. Two contributors never get one identifier in one file: a domain suffix is added, and a hash suffix when the domain is the same. `health.ownership.botPatterns` matches the local part of the author email or the full value, so each pattern that matched before still matches. Reviewer routing in the audit brief leaves out the reviewer in the `anonymized` mode and for a reviewer with two emails. No JSON field is added or removed.
- **`fallow flags` omits the unconfigured-detector diagnostics** (2026-11-20, [#4845](https://github.com/fallow-rs/fallow/issues/4845)): `fallow flags --format json` no longer reports `boundaries-not-configured` and `rule-packs-not-configured` in `workspace_diagnostics[]`. The flag scan runs the dead-code pass to match flags with unused exports, and that pass records the two kinds. `fallow flags` runs no boundary or policy check, so the two kinds gave no reason for a missing flag. The other kinds stay, for example `node-modules-missing`, `skipped-large-file` and `source-parse-degraded`. The field keeps its shape, so `schema_version` stays at `8`. A consumer that read the two kinds from this envelope reads them from `fallow dead-code --format json`.
- **A save or report path in `/tmp` is allowed on every Unix** (2026-11-20, [#4845](https://github.com/fallow-rs/fallow/issues/4845)): the save and report flags may write into `/tmp` on each Unix, beside the system temp directory. On macOS `TMPDIR` names a per-user folder, so `--save-baseline /tmp/x.json` exited 2 before. On Linux `/tmp` is usually the system temp directory, so nothing changes there. No envelope field changes, and no `schema_version` moves.
- **The rule rows name `fallow architecture` for the architecture rules** (2026-11-20, [#4883](https://github.com/fallow-rs/fallow/issues/4883)): in `fallow schema`, `fallow schema --cli-reference`, `npm/fallow/capabilities.json` and `npm/fallow/rule-registry.json`, the rows of `circular-dependency`, `re-export-cycle`, `package-cycle`, `boundary-violation`, `boundary-coverage`, `boundary-call-violation` and `policy-violation` have `command: "architecture"` and the `filter_flag` `--cycles`, `--boundaries` or `--policy`. Before, they had `command: "dead-code"` and the deprecated `dead-code` option. The new field `deprecated_filter_flag` holds that deprecated option, and it is `null` on every other row. A consumer that runs `fallow <command> <filter_flag>` gets the current form, which works. A consumer that selects rows by `command == "dead-code"` no longer finds these seven rows. The findings stay in the same dead-code arrays, and MCP `rules` still selects them with the old names.
  - Each deprecated command and option of the manifest and of the CLI reference has a `deprecated` object with the `replacement` invocation. The field is absent when the command or option is not deprecated.
  - `fallow dead-code --circular-deps`, `--re-export-cycles`, `--package-cycles`, `--boundary-violations` and `--policy-violations` print one stderr warning for each option that names the replacement. `--quiet` removes the warning. The options select the same findings as before.
- **`publicPackages` exempts only the public surface of a package** (2026-11-20, [#4849](https://github.com/fallow-rs/fallow/issues/4849)): fallow used to remove every unused-export, unused-type, unused-class-member and unused-enum-member finding under the root of a package that `publicPackages` selects. Now fallow removes only the findings on the public surface: the entry points of the package, each declaration that they export or re-export, and the members of each class or enum on that surface. An export or a member that the surface cannot reach is reported, so a project with `publicPackages` can get new findings and exit with code 1. To keep a finding hidden, export it from an entry point of the package or suppress it inline.
- **The entry point `source` names the package.json field** (2026-11-19, [#4831](https://github.com/fallow-rs/fallow/issues/4831)): the `source` value of each `entry_points[]` entry in `fallow project info --entry-points --format json` is an open set of strings. An entry point that a package.json field declares has the source `package.json <field>`, for example `package.json main`, `package.json bin` or `package.json exports`. This is also true for a wildcard target such as `"main": "./src/*.ts"`. Before, the root package and each workspace package used `package.json main` for each field, a nested package used `package.json exports`, and each wildcard target used `package.json exports`. The values `package.json types`, `package.json typings`, `package.json source` and `package.json browser` are new. A consumer must not match `source` against a closed list. To find each package.json entry point, match the `package.json ` prefix, and read an unknown value as an entry point of another kind. The prefix also matches `package.json script`, the source of a file that a package.json script runs. No `schema_version` moves.
- **`fallow mutation` reports a run whose tests lost a resource of the host** (2026-12-23, [#7302](https://github.com/fallow-rs/fallow/issues/7302)): `errors[]` of the `mutation` report has the new code `unreliable-baseline` when 5 or more tests passed in the dry run and in a later run, and also failed with no active mutant in the same order. A test that never passes a second time in one process stays a baseline failure and does not count. In such a run, a mutant that lost a covering test and that no other test detects has the status `runtime_error`. Before, its status was `no_coverage`, `survived`, `not_killed_by_target` or `pruned`. When such a run has a minimum score or a minimum coverage, its gate entries are `skipped`, and it exits `2` with the new error code `FALLOW_MUTATION_UNRELIABLE_BASELINE`. Before, the exit code was `0` or `1`. This code has priority over `FALLOW_MUTATION_BASELINE_FAILED`. Without a minimum, or with `--report-only`, the exit code changes only when no mutant has a test result: the run then exits `2` with `FALLOW_MUTATION_BASELINE_FAILED`, the existing rule for baseline failures. `baseline_failures[]` names each of the failed tests, so the completion is `partial`. No field and no `schema_version` changes. A report without the new code is not proof of a reliable run.
- **`fallow mutation` checks each kill by an error with a run without a mutant** (2026-12-23, [#7324](https://github.com/fallow-rs/fallow/issues/7324)): a test that throws an error that is no assertion failure kills a mutant only when the test passes in a later control run. Before, `fallow mutation` did this control run only under host load. When the killing test fails in the control run, the mutant runs again without that test, so its status can be other than `killed`. When no more run follows, or when the mutant has no other covering test, its status is `runtime_error`, and `errors[]` has one entry with the new code `unproven-kill` for the mutant. Before, a mutant whose only killing test failed in a control run was `no_coverage`. This mutant is not in `summary.score`, but the `mutation-min-score` gate counts it as a survivor. The `observed` value of the gate can thus be lower than `summary.score`. The gate entry then has the new optional object `observed_adjustment` with `reason` (`unproven-kill`) and `count`. `reason` is an open set. When each kill of a run is unproven, `summary.score` is null, but `observed` is 0 and the gate fails for each minimum above 0. When the time budget or a signal ends the run before the control run, the mutant is `pending` and no longer `killed`. `pending_reason` has the new values `time-budget` and `interrupted` for such a mutant, and `summary.unchecked_kills` gives their number. A mutant that did not run because no covering test passes any more in a restarted companion is `pending` with the new reason `no-passing-test`, and `summary.no_passing_test` gives the number. Before, its status was `runtime_error`. Both summary fields are absent when they are zero. In a run with the code `unreliable-baseline`, a mutant that only kills without proof detect is `runtime_error`. In the target-first mode of `--kill-matrix-for`, the score gate entry is always `skipped`, also when a mutant has the code `unproven-kill`. The result cache and the journal of `--resume` do not store a kill without its control run. The journal gets such a kill 60 seconds after it, or at the end of the run. No `schema_version` changes.
- **`fallow mutation` adds `mutation.include` and `mutation.ignore` config keys** (2026-12-10, [#6130](https://github.com/fallow-rs/fallow/issues/6130)): two optional project-root-relative glob lists in `mutation` filter mutation runs without affecting `check`, `health`, or `duplication`. Both default to `[]` and use the shared path-glob validation and matching rules of `health.ignore` and `duplication.ignore`. `mutation.include` filters `--all` and changed-code runs when non-empty, while explicit positional CLI paths override `mutation.include`. `mutation.ignore` applies to `--all`, changed-code, and explicit path runs and takes precedence over `mutation.include`. When `mutation.ignore` excludes an explicit CLI path, `unmatched_path_reasons[].reason` reports the new kebab-case value `mutation-ignored`. The change is additive and no `schema_version` moves.
- **`fallow mutation` selects Vitest projects** (2026-11-18, [#4785](https://github.com/fallow-rs/fallow/issues/4785)): the new repeatable `--runner-project <name>` flag and the new optional `mutation.runnerProjects` config key select the Vitest projects of a run, as the Vitest `--project` flag does. The change is additive. Without them, the run uses each project as before. Only the Vitest runner accepts a selection; otherwise the run exits with code 2 and the context `mutation.runnerProjects`. The companion `init` request gains the optional `options.projects` list. The resume journal header gains the optional `runner_projects` field, and a journal without it reads as no selection.
- **The churn cache records the root and the cutoff that it covers** (2026-11-21): the churn cache moves to version 10. It stores a hash of the project root and the oldest commit time that the entry covers. A version 9 cache is rejected and rebuilt once. Two project roots that share one absolute `FALLOW_CACHE_DIR` no longer read the churn of each other. Each run of a different root replaces the entry. The history walk reads the commit that fallow read at the start of the run. The window cutoff applies to each commit: a commit in the window that is an ancestor of an older-dated commit counts in a cold run, as it did in a warm run. Hotspot numbers can change for a repository with such commits. A cold run reads the commit list of the full history. Git older than 2.37 keeps the walk that stops at the first older commit. The JSON output does not change.
- **The churn cache keys on the shallow state of the clone** (2026-11-11): the churn cache moves to version 9. It stores whether the clone is shallow and a hash of the shallow boundary file. After `git fetch --unshallow` or `git fetch --deepen`, the next `health` run reads the full history again, so the result is the same as a `--no-cache` run. A version 8 cache is rejected and rebuilt once. The JSON output does not change.
- **The MCP response cap is 1,000,000 bytes, and the refusal names the parameters that narrow the tool** (2026-11-11): a tool call without `max_output_bytes` was refused only over 16 MiB. That cap is far above the context window of an agent. A host then cut the result, or saved it to a file that the agent could not read in one pass. The default server cap is now 1,000,000 bytes, the same as the default result cap of Code Mode. The server operator sets a different cap with `FALLOW_MCP_MAX_OUTPUT_BYTES` (at most 16 MiB). `max_output_bytes` on a call still only lowers the server cap. A response over the cap gets the refusal that the output-limit entry below records: `isError`, `error: true`, `exit_code: 2` and `code: FALLOW_MCP_SUBPROCESS_OUTPUT_LIMIT`. The refusal body adds the optional array `narrow` with the parameter names of the refused tool that make its output smaller, for example `rules`, `file` and `workspace` on `analyze`, or `top` on `find_duplication` and `check_health`. A tool that has no such parameter omits `narrow`. The `help` text changes. A host that needs the old behavior sets `FALLOW_MCP_MAX_OUTPUT_BYTES=16777216` in the server environment. No `schema_version` moves, because the refusal body is not a versioned envelope.
- **`cache.dir` in a config file must be inside the project** (2026-11-10): a config file can come from the analyzed repository, so a `cache.dir` value that is an absolute path outside the project root, a path with `..` that leaves the root, the root itself, or a path in `.git` is now ignored. The run prints a warning and uses the default `<root>/.fallow`. A relative or absolute `cache.dir` inside the root works as before, with its `..` parts resolved. `FALLOW_CACHE_DIR` still moves the cache to any directory, so a CI job that kept a shared cache outside the project through `cache.dir` sets `FALLOW_CACHE_DIR` instead. `fallow audit-cache prune` follows the same rule. No envelope field changes, and no `schema_version` moves.
- **SARIF columns count UTF-16 code units** (2026-11-09, [#4405](https://github.com/fallow-rs/fallow/issues/4405)): each SARIF `region.startColumn` is now a 1-based column in UTF-16 code units, the default of SARIF 2.1.0 when a run has no `columnKind` (section 3.14.17). Before, the value was the byte column plus 1. This applies to every command with `--format sarif`, to `--sarif-file`, and to `fallow report --from <file> --format sarif`. The value changes only on a line with non-ASCII text before the column, and the result now points at the finding in a code scanning view. Fallow reads the source line to convert the column. When the line cannot be read, the column stays the byte column. The run still has no `columnKind`. The `partialFingerprints` values do not change, because they keep the byte column, so code scanning keeps each existing alert. JSON column fields stay 0-based byte columns.
- **Duplication columns count bytes** (2026-11-09, [#4378](https://github.com/fallow-rs/fallow/issues/4378)): `start_col` and `end_col` of a clone instance (`clone_groups[].instances[]` in `fallow duplication --format json` and in each envelope that embeds the instance) are now 0-based byte column offsets, the same as the column fields of the other analyses. Before, these fields counted characters. The value changes only on a line with non-ASCII text before the column. The LSP reads the fields as byte columns, so clone diagnostics and hovers on such lines are now correct. SARIF and the GitHub annotations now give clone columns in the same unit as the columns of the other analyses. A consumer that read the fields as character columns must count the bytes of the line instead. `schema_version` does not change, because the field type and the ASCII values stay the same.
- **Default and namespace imports of `child_process` and `vm` resolve to the `node:` path** (2026-11-06, [#4234](https://github.com/fallow-rs/fallow/issues/4234)): `fallow security` now resolves `cp.exec(x)` after `import cp from "child_process"` or `import * as cp from "node:child_process"` to `node:child_process.exec`, as for a `require()` binding. The same applies to `vm`. A call through a member binding of a Node module also joins the `node:` path: `fsp.readFile(x)` after `import { promises as fsp } from "fs"` gives `node:fs.readFile`. The callee text in `evidence` and in `candidate.sink.callee` changes to match, for example `child_process.spawn()` becomes `node:child_process.spawn()`. The `security-check-removed` evidence of the audit brief names a `vm` sink without the module prefix, for example `runInNewContext`. `finding_id` does not change, because it hashes the rule, path, line and column. A `promises as fs` alias no longer matches the ungated `fs.*` rows, so build and CLI code that uses this alias gives fewer `path-traversal` candidates. A default or namespace import of `fs` keeps its written callee.
- **Raw SQL methods on a query-builder call chain are security candidates** (2026-11-05, [#4225](https://github.com/fallow-rs/fallow/issues/4225)): `fallow security` now resolves `whereRaw`, `havingRaw`, `orderByRaw`, `$queryRawUnsafe` and `$executeRawUnsafe` on a call result, for example `db("t").whereRaw(x)`, `knex("users").where("id", 1).orderByRaw(x)` or `getPrisma().$queryRawUnsafe(x)`, and on a `this` field, for example `this.prisma.$queryRawUnsafe(x)`. The callee keeps a `()` suffix for each call (`db().whereRaw`) and a `this` root (`this.prisma.$queryRawUnsafe`), and the matching `*.` rows of the `sql-injection` matcher match it. Other `*.` rows do not resolve on a call result. No category id, field or `schema_version` changes, and existing candidates keep their ids. A CI run with `--gate new` can report the new candidates. `unresolved_callee_sites` can drop, because these calls now resolve.
- **Production mode leaves out user support entries** (2026-11-03, [#4068](https://github.com/fallow-rs/fallow/issues/4068)): in production mode for dead code (`--production`, `production: true` or `production: { deadCode: true }`), a file that only entries of user plugins (inline `framework[]` entries and plugin files) with an explicit `"entryPointRole": "support"` match is no longer an entry point. A user plugin that sets no role keeps its entries. It gets no finding, and its imports credit no export, file or dependency. A production run can therefore report new `unused-export`, `unused-file` and `unused-dependency` findings, and `entry_points.total` can drop. Re-save a production baseline in the same commit. A file that another entry source also seeds, or that the analyzed code imports, does not change. The production `health` vital signs that come from dead code, such as `vital_signs.dead_export_pct`, follow the new result. Normal runs, built-in plugin entries, `duplication`, the exit codes and the JSON schema do not change.
- **`vm.Script`, `vm.compileFunction` and `<script>` `setAttribute("src", x)` are security candidates** (2026-11-03): the `code-injection` `vm` row now also matches `vm.compileFunction` and `node:vm.compileFunction`. A new `code-injection` `new-expression` row matches `vm.Script` and `node:vm.Script`, so `new vm.Script(code)` and `new Script(code)` from a named import or a `require("vm")` binding are candidates. A literal code argument and a local class named `Script` stay quiet. The extractor writes `HTMLScriptElement.src` for `el.setAttribute("src", x)` when `el` is a local bound to `document.createElement("script")`, and the existing script element row matches it. `setAttribute("src", x)` on another element stays quiet. No category id, field or `schema_version` changes, and existing candidates keep their ids. A CI run with `--gate new` can report the new candidates.
- **Fewer source-free security candidates, and a category on every security finding** (2026-11-02): `fallow security` no longer reports `dynamic-regex` or `header-injection` for a value that does not trace to untrusted input. It reports `path-traversal` for `path.join` / `path.resolve` only when untrusted input is in the argument, or the same module or every direct importer reads untrusted input. A CLI argument (`process-argv`) does not count for this row. A test, story or tooling-config file, and a `process.env` / `import.meta.env` secret, no longer start an untrusted-source trace, so `reachability`, `taint_flow` and `severity` can drop for some candidates. `process.env` no longer makes a sink `source_backed` outside `secret-to-network` and `secret-pii-log`, so `candidate.source_kind` is `process-env` or `import-meta-env` only on those categories. `req.url`, `req.originalUrl` and `req.headers` (also on `request`) now count as `http-request-input`, so a source-backed row such as `secret-pii-log` or `mass-assignment` can report a new candidate where code logs or copies them. `event.data` counts as `message-event-data` only for a message-event receiver name, and `.search` / `.hash` count as `location-input` only on `location`. The secret-leak `client-server-leak` finding now carries `category: "client-server-leak"` (also in `candidate.sink.category`), where the field was absent before. The field was already optional and already present on `server-only-import`, so the type does not change and `schema_version` does not change. A consumer that read an absent `category` as "secret leak" must also accept `"client-server-leak"`. Rule ids, `finding_id` values and SARIF fingerprints do not change. A saved baseline or a `--gate new` run sees fewer candidates, plus the new request-input candidates above.
- **Security sinks on complex objects, named `vm` bindings and `<script>` elements are candidates** (2026-11-02): `fallow security` now resolves the object of an `innerHTML` or `outerHTML` assignment when it starts with `this`, holds a TypeScript non-null or `as` wrapper, an optional chain or a call (`document.getElementById(id).innerHTML = x`). The callee keeps a `()` suffix for a call. `insertAdjacentHTML` and the new `*.createContextualFragment` `dangerous-html` row resolve on a call result too. A named import of `vm` and a `require("vm")` binding give the callee `node:vm.<member>`, and the `code-injection` `vm` row matches it. `new Function(...names, body)` reports the body. Two new `code-injection` rows match `HTMLScriptElement.src` and `HTMLScriptElement.text`, `textContent` or `innerText`, which the extractor writes only for a local bound to `document.createElement("script")`. No category id, field or `schema_version` changes, and existing candidates keep their ids. A CI run with `--gate new` can report the new candidates. `unresolved_callee_sites` can drop, because these assignment objects and calls now resolve.
- **Security sinks behind evasion syntax and iframe `srcdoc` are candidates** (2026-11-02): `fallow security` now reports a `dangerous-html` candidate for a non-literal iframe `srcdoc` (`frame.srcdoc = x`, `frame.setAttribute("srcdoc", x)`, JSX `srcDoc={x}`, Vue `:srcdoc`, Svelte `srcdoc={x}`, Angular `[srcdoc]`). It reports `code-injection` for `(0, eval)(x)`, `globalThis.eval(x)`, a computed `window` key that folds to `eval`, a local alias such as `const e = eval`, `Function(x)`, `x.constructor.constructor(x)` and a concatenated `setTimeout` string. A computed key that folds to a constant (`el["inner" + "HTML"] = x`) resolves to the static member, and a JSX spread of an object literal reports its sink props. No category id, field or `schema_version` changes, and existing candidates keep their ids. A CI run with `--gate new` can report the new candidates. `unresolved_callee_sites` moves in both directions: a callee with a constant computed key is now resolved, and an assignment whose key concatenates a string with a dynamic part (`el[prefix + "HTML"] = x`) is a new `computed-member` blind spot.
- **The `bun test` companion of `fallow mutation` can run each file of a passing process alone** (2026-12-12, [#6280](https://github.com/fallow-rs/fallow/issues/6280)): a `run` request adds the optional boolean `isolate_passing_batches`. A `run_result` adds the optional boolean `isolated_after_pass`. A companion that runs each test file alone ignores the request field and leaves out the result field. The `mutation` report adds no field. No `schema_version` moves.
- **The mutation companion emits per-file `dry_run_progress` notifications and config adds `mutation.setupTimeout`** (2026-12-10, [#6129](https://github.com/fallow-rs/fallow/issues/6129)): the runner protocol adds the `dry_run_progress` response type (`file`, `completed`, `total`) during `dry_run`. Each valid notification resets the stall timer while a single hung test file still times out at `--setup-timeout`. Out-of-order or non-`dry_run` notifications fail closed as a protocol fault. `MutationConfig` adds the optional `setupTimeout` duration string (`--setup-timeout` wins). Both changes are additive, and no `schema_version` moves.
- **The Vitest companion of `fallow mutation` lists the test files of the unselected projects** (2026-11-30, [#5507](https://github.com/fallow-rs/fallow/issues/5507)): the runner protocol adds the request `list_unselected` with `test_files`, and the response `unselected_listed` with `test_files`. The scheduler sends the request only when `init` selects projects and the runner does not list some static test files. An `error` response keeps each file in `test-files-not-discovered`. Any other fault also keeps each file, and the scheduler starts a new companion. The `mutation` report adds no field. No `schema_version` moves.
- **The companion `init` request names the probe-only files** (2026-12-06, [#5893](https://github.com/fallow-rs/fallow/issues/5893)): a run with reach selection sends the optional `options.probe_only_files` list: the files whose copy in the run directory has only entry probes. The Vitest adapter keeps these copies in the transform cache of the run directory. A run without reach selection sends no list. The dry-run key leaves the list out, so stored dry runs stay valid. The `mutation` report adds no field. No `schema_version` moves.
- **The Vitest companion of `fallow mutation` checks the worker mode for each set of tests** (2026-11-27, [#5423](https://github.com/fallow-rs/fallow/issues/5423)): the runner protocol adds the request `check_workers`, the response `workers_checked` and the capability `worker_check`. A `run` request adds the optional `worker_mode`. A `dry_run_result` no longer sends `worker_mode`, an `adopt` request no longer sends `worker_modes`, and an entry of the dry-run store no longer keeps `worker_mode` (an older entry with the field still loads). The `mutation` report adds no field. No `schema_version` moves.
- **The `fallow mutation` report counts the worker mode of the mutant runs** (2026-11-27, [#5423](https://github.com/fallow-rs/fallow/issues/5423)): `runner` adds the optional object `worker_modes` with the keys `isolated`, `shared` and `reused`, each an object with `runs` and `duration_ms`. The key is absent when no mutant run stated a mode. The runner protocol adds the optional `worker_mode` (`isolated`, `shared` or `reused`) to a `run_result`. No `schema_version` moves.
- **`fallow mutation --compare` accepts `--fail-on-regression`** (2026-12-27, [#7818](https://github.com/fallow-rs/fallow/issues/7818)): the global option was rejected on `fallow mutation` before. With `--compare`, a run that no longer detects a mutant of the saved report exits 1. A compare without a verdict exits 2 with the existing code `FALLOW_MUTATION_COMPARE_INCOMPLETE`. The `compare` object adds the optional object `gate` with `verdict` (`pass`, `fail` or `incomplete`), `previously_detected` and `reasons[]` (`reason`, and `files` or `mutants`). Treat `reason` as an open set. `gate_outcomes` adds the name `mutation-regression`, with the number of lost mutants in `observed` and `0` in `threshold`. Its status is `skipped` without a verdict. `fallow report --mutation-report` merges this entry into the analysis envelope. Without the option, the report and the exit code do not change. No `schema_version` changes.
- **The `fallow mutation` report gives the cause of each timeout** (2026-12-09, [#5994](https://github.com/fallow-rs/fallow/issues/5994)): a `timeout` mutant result adds the optional `timeout_cause`, `loop_check` or `clock`. `summary` adds the integer `clock_timeouts`, the number of `timeout` mutants with the cause `clock`. The score formula does not change, and clock timeouts stay in the score. Both fields are additive. No `schema_version` moves.
- **The `fallow mutation` report marks a survivor with no retry and counts the worker checks that timed out** (2026-11-30, [#5542](https://github.com/fallow-rs/fallow/issues/5542)): a mutant result adds the optional `unretried: true` for a `survived` or `timeout` mutant that got no retry because the time budget ended. `runner.worker_modes.checks` adds `timeouts`, the number of `check_workers` requests that gave no answer before their wait or the time budget ended. Both fields are additive. No `schema_version` moves.
- **The `fallow mutation` report counts the worker checks** (2026-11-29, [#5526](https://github.com/fallow-rs/fallow/issues/5526)): `runner.worker_modes` adds the object `checks` with `requests` (the number of `check_workers` requests) and `duration_ms` (their time). `worker_modes` is now also present when a check ran and no mutant run stated a mode. No `schema_version` moves.
- **A restarted Vitest companion of `fallow mutation` takes the test index of the first dry run** (2026-11-27, [#5419](https://github.com/fallow-rs/fallow/issues/5419)): the runner protocol adds the request `adopt`, the response `adopted` and the capability `adopt`. A `dry_run_result` adds the optional `tests[].index` (an opaque entry of a passing test) and the optional `worker_mode` (`files` and `reused`). A companion without the capability keeps the dry run of each restarted companion. The `mutation` report adds no field. A `baseline_failures[]` message can start with the new reason "the test did not pass in a control run of a restarted companion that took it from the first dry run"; consumers that split the message on a known reason must accept it. No `schema_version` moves.
- **A workspace package that looks published gets a `publicPackages` hint** (2026-11-27, [#5335](https://github.com/fallow-rs/fallow/issues/5335)): one new open-set `workspace_diagnostics[]` kind, `public-package-candidate`, names a workspace package that `publicPackages` does not list, that is not `"private": true`, that has an `exports`, `main` or `module` field, and that has findings on the exports or members that its entry publishes. The entry has the string `package` and the integer `findings`, the number of findings on the exports or members of the package entry, before a baseline. `path` is the package directory. A `--workspace` run keeps only the entries of the selected packages, and a `--changed-since`, diff or `--file` run has no entry. The entry is a hint: it has no `degrades_analysis`, prints no `WARN` line, and changes no finding, count or gate. SARIF has it as a `toolConfigurationNotifications` entry with `setting` `publicPackages`. Human output has one stderr note, and Markdown has a "Packages that look published" section.
- **An added `fallow-ignore` comment shows its kinds and reason in the diff-risk section** (2026-11-02): an `added-suppression` finding whose `evidence` is `fallow-ignore` adds the optional object `suppression` with `kinds` (the kebab-case kinds in source order, empty for a blanket comment), `reason` (the text after `--`, or `null`) and `security_without_reason`. `security_without_reason` is `true` when the comment names `security-sink` or `security-client-server-leak` and has no reason. A blanket comment without a kind also hides security findings, but it does not set the flag. This keeps the signal quiet for projects that do not run security analysis. For such a finding, `message` reads "The change adds a `fallow-ignore` comment that hides a security finding and gives no `-- <reason>`", and the `suppression-added` signal of the review brief reads `fallow-ignore added (<security kinds>, no reason)`. The object is absent for other suppression tokens, such as `eslint-disable`, and for a comment that is not at the start of its line. The severity, the verdict, the exit code, the finding id inputs and the existing suppression syntax do not change, and nothing becomes an error by default. The field is additive and optional, so no `schema_version` moves. The `-- <reason>` syntax already applies to every kind, and `fallow project suppressions --format json` already lists `reason` and `reason_present` for each marker. The advisory covers only comments that the diff adds. To find existing security suppressions without a reason, run `fallow project suppressions --format json` and select the markers with `reason_present: false`.
- **`effect.schemaExportsAsTypes` moves Effect schemas to `unused_types`** (2026-11-02): the option is off by default, and a run without it keeps its output. With the option on, an unused Effect schema export moves from `unused_exports[]` to `unused_types[]`, with the `unused-type` rule id, severity and suppression token. Its `is_type_only` stays `false`, because the export is a value, so a consumer must not read `unused_types[]` as a list of type-only exports. When a schema and its same-name type alias are both unused, `unused_types[]` holds one finding at the schema, because the two have the same finding id. The move changes the baseline key and the finding id of each such finding. Re-save the baseline in the same commit that turns the option on. No `schema_version` moves.
- **Code configs support `customRules` with `PolicyRuleKind::Custom` (`"custom"`)** (2026-12-25): code configs (`fallow.config.{ts,mts,js,mjs}` with opt-in trust) may declare `customRules` that query the module graph and extracted import/export facts over batched worker RPC and report `policy-violation` findings with `kind: "custom"`. Findings carry stable `dc1:policy-violation:` finding ids, honor `// fallow-ignore-next-line policy-violation:<namespace>/<id>` and `// fallow-ignore-file policy-violation:<namespace>/<id>`, respect per-file `overrides`, and fail with exit code 2 (`FALLOW_CODE_RULE_FAILED`) when a rule throws. Static JSON/TOML configs and code configs without `customRules` keep their existing `af1:` fingerprint unchanged; configs with `customRules` fold their rules and tracked module, file, glob, and `ctx.env.get` inputs into `af1:` and into the audit base snapshot key (`AUDIT_BASE_SNAPSHOT_CACHE_VERSION` bumped to `4009`).
- **`banned-import` rules accept `denyNames` and `matchSubpaths`, and `rulePacks` accepts inline pack objects** (2026-12-25): all three additions are additive and optional, and existing rule packs keep their output. `denyNames` is mutually exclusive with `allowNames` and reports `matched` as `<specifier>: <binding>`. `matchSubpaths` defaults to `true`; setting it to `false` matches exact specifiers only and rejects trailing `/*` patterns. `rulePacks` entries accept either a project-root-relative path string or an inline rule-pack object. The pack version stays 1, so older builds reject these fields or inline entries at config load. The `guard` JSON gains the optional `denied_names` and `match_subpaths` fields, and `rule-pack list` JSON gains the optional `denyNames` and `matchSubpaths` fields. The `fallow` npm package adds the `fallow/config` subpath export with `defineConfig`, `definePlugin`, `defineRule`, and generated TypeScript types.
- **`banned-import` rules accept `allowNames`** (2026-11-01, [#4072](https://github.com/fallow-rs/fallow/issues/4072)): the field is an additive, optional rule-pack field, and rules without it keep their output. A rule that sets it reports `matched` as `<specifier>: <binding>`, so the findings of that rule get new baseline keys and finding ids. Re-save the baseline in the same commit. `--fail-on-baseline-growth` reports the new keys. The pack version stays 1, so an older build stops with `unknown field` when it loads such a pack. The `guard` JSON gains the optional `allowed_names` field, and the `rule-pack list` JSON gains the optional `allowNames` field.
- **`banned-call` rules match `new` expressions** (2026-11-01, [#4071](https://github.com/fallow-rs/fallow/issues/4071)): a `callees` pattern and a `boundaries.calls.forbidden` pattern now also match a `new` expression, so `Date` covers `new Date()`. The new finding has `matched` or `callee` set to `new Date`. Findings for the call form keep their id, fingerprint and baseline key. A rule with severity `error` can now fail the gate, and a saved baseline does not cover the new findings. To preview them, run `fallow config rule-pack test`. To accept them, set the rule severity to `warn` or save the baseline again. `banned-effect` does not change.
- **Runtime coverage totals are null for a partial capture** (2026-10-31): `runtime_coverage.summary.functions_tracked`, `summary.functions_unhit` and `summary.coverage_percent` are now nullable. They are null when the cloud reports a positive-only partial capture (the Vercel integration), because that capture cannot see a function that did not run. The new optional `summary.capture_policy` is `positive_only` for such a report, and `summary.functions_untracked` then also counts the functions without a call. A full capture gives the same numbers as before. Every envelope that embeds the summary bumps: `health` to `13`, `audit` to `14`, the bare combined envelope to `15`, the audit brief to `14`, and `coverage-analyze` to `"3"`. A consumer that reads these totals must accept null.
- **`--explain` lists only the rules of the reported findings** (2026-10-29, [#3992](https://github.com/fallow-rs/fallow/issues/3992)): `_meta.rules` of `fallow dead-code --format json --explain`, of its `--group-by` form, of `fallow architecture` and of the `_meta.check` block of the bare combined run now holds only the rule codes whose result array has at least one finding in the run. A grouped report lists the rules of every group it shows. `missing-suppression-reason` stays only when a stale suppression reports a missing reason, and `stale-suppression` stays only when another stale suppression is reported. A run without findings has no `rules` key. Before, the map held every rule. The MCP server and the programmatic API apply the same rule. The shape of each entry does not change, so `schema_version` does not change. To read the text of any rule, run `fallow explain <rule>` or `fallow schema`.
- **Template files count as CSS class references** (2026-10-27, [#3917](https://github.com/fallow-rs/fallow/issues/3917)): `fallow health --css` now reads files with the extensions `liquid`, `njk`, `hbs`, `handlebars`, `twig`, and `blade.php`, plus the extensions in the new `markupExtensions` key. Any class-like word in such a file counts as used, so `unreferenced-css-class` can report fewer classes. Templates are more lenient than Markdown, which counts only when it has dynamic class syntax: a common word such as `hidden` or `title` in a template credits that class. `{{` is now also an interpolation marker for a class prefix in every dynamic source, including `.vue`, `.html`, `.md` and `.astro` files. The files do not join source discovery. The text walk that reads these files and Markdown now honors `.gitignore` and `.ignore` files, `ignorePatterns` and `--max-file-size`, reads only regular files, and skips `vendor/`, `out/`, `.output/`, `.venv/` and `storage/`. The `verify-unused` action of a class names the template extensions that the scan read, in its description and its `grep` command.
- **The GitHub Action requests the branded token only when it posts** (2026-10-21): the internal `Fallow branded token` step runs only on a `pull_request` event with `comment: true`, or with `review-comments: true` for a command other than `fix`, and never for `security`. On other runs the step is skipped, no OIDC token is requested, and `FALLOW_TOKEN_BRANDED` is not written. The `branded-token` input default moves from `'true'` to `'auto'`. `auto` keeps the branded behavior, but a missing `id-token: write` permission now falls back to `github-token` without a log line. An explicit `true` keeps one fallback line, and the line no longer suggests a permission. `false` is unchanged.
- **Export traces name the plugin that credits an export** (2026-10-21): `--trace FILE:NAME` and `--trace-file` add an optional `plugin_credits` list. Each entry has the `plugin` and the `pattern` of a plugin rule that marks the export as used, for example the `default` export of a Next.js page or the export that a Serverless handler names. The config-file credits count only under `includeEntryExports`, the same as in the analysis. When the file is reachable and the export has a credit, `is_used` is now `true` and `reason` names the plugin. Before, such an export traced as `is_used: false`, although the analysis did not report it. A star re-export collision keeps `is_used: false`.
- **`ignoreFindings` covers the parse degradation of a covered file** (2026-10-20): a file that `ignoreFindings` covers and that parses with errors no longer reports a `source-parse-degraded` entry in `workspace_diagnostics[]`, no longer prints the stderr parse warning, and no longer counts for the opt-in `parse-error` gate. Its partial parse also no longer gives other findings the `incomplete-import-graph` or `incomplete-file-analysis` caveat, so their actions can become auto-fixable again. This also applies when the covered file is reachable or an entry point, for example a fixture that a `dynamicallyLoaded` glob loads. If a covered file is valid but fails to parse (for example new syntax that the parser does not support yet), an import in it that fallow does not see can make another module read as unused, and no caveat or diagnostic shows this. The pattern counts as matched, so the `ignore-findings-pattern-unmatched` note no longer fires for a pattern that covers only broken files. A broken file outside `ignoreFindings` is reported as before. Use `ignoreFindings` this way only for files that are broken on purpose, such as syntax-error test fixtures.
- **A quiet run hides analysis-diagnostic warnings on stderr** (2026-10-20): `--quiet`, `--ci` and `FALLOW_QUIET` now also hide the stderr `WARN` lines that repeat a `workspace_diagnostics[]` entry or describe the analysis inputs: workspace diagnostics such as parse degradations, the tsconfig chain warning, re-export cycles, skipped `package.json` entry points and a refused graph cache. These lines use the tracing target `fallow::analysis_diagnostic`. The JSON envelope does not change. An explicit `RUST_LOG` (for example `RUST_LOG=warn`) shows them again. Config-load warnings, such as an unknown key under `workspaces`, and the explicit stderr notes of gates and baselines print as before.
- **Dead-code baselines record the install state** (2026-10-20): a dead-code `--save-baseline` writes the additive optional key `analysis_identity.node_modules` (`present` or `missing`). A legacy file without the key loads as before, and its install state is unknown. An older binary ignores the key. `baseline prune` keeps it. When a run loads a baseline that records the other install state, the run adds the new open-set `workspace_diagnostics[]` kind `baseline-install-state-mismatch` with `baseline_node_modules`, `run_node_modules`, the baseline file as `path`, and `degrades_analysis: true`, and prints the message on stderr also under `--quiet`. The comparison and the exit code do not change. This applies to `dead-code`, the bare run, `audit --dead-code-baseline` and the programmatic dead-code API. `duplication` and `health` baselines do not record an install state. No `schema_version` moves.
- **`fallow mutation` selects a runner config file** (2026-10-19, [#3598](https://github.com/fallow-rs/fallow/issues/3598)): the new `--runner-config <path>` flag and the new optional `mutation.runnerConfig` config key select the Vitest config file of a run. The change is additive. Without them, Vitest finds its config as before. The file must exist inside the project root, and only the Vitest runner accepts it; otherwise the run exits with code 2 and the context `mutation.runnerConfig`. The result cache key of a run with a selected config also hashes that file.
- **A single `*` in `entry` and `dynamicallyLoaded` globs stays within one path segment** (2026-10-16, [#3490](https://github.com/fallow-rs/fallow/issues/3490)): before this change, a single `*` in these two fields also matched `/`. For example, `src/*.ts` matched `src/a/b.ts`, and `*.config.ts` matched config files at any depth. Now only `**` crosses directories. These fields can now match fewer files, so fallow can report new unused files and exit with code 1. To keep the old match, change the single `*` to `**`, for example `src/**/*.ts` or `**/*.config.ts`. The next entry applies the same rule to the other config path globs.
- **A single `*` stays within one path segment in every config path glob** (2026-10-16): the rule of the previous entry now also applies to `ignorePatterns` (and its `!` exceptions), `ignoreFindings`, `overrides[].files`, `ignoreExports[].file`, `ignoreCatalogReferences[].consumer`, `duplication.ignore`, `similarCode.ignore`, `health.ignore`, `health.thresholdOverrides[].files`, `boundaries.zones[].patterns`, `boundaries.coverage.allowUnmatched`, the rule-pack `files`, `exclude` and `allowedFiles` globs, and the `framework[]` fields `usedExports[].pattern`, `manifestEntries[].manifests` and `detection.pattern`. Before this change, a single `*` in these fields also matched `/`. For example, `ignorePatterns: ["src/generated/*"]` also ignored `src/generated/a/b.ts`, and `overrides[].files: ["*.test.ts"]` matched test files at any depth. Now `src/generated/*` matches only the files directly in `src/generated`, and `*.test.ts` matches only test files at the project root. This is not the gitignore rule. In `.gitignore`, `src/generated/*` also ignores the subfolders of `src/generated`, because git does not go into an ignored directory. Fallow matches the glob against each file path, not against each directory, so a line copied from `.gitignore` into `ignorePatterns` can match fewer files. A narrower ignore or override can show new findings and exit with code 1. To keep the old match, change the single `*` to `**`, for example `src/generated/**` or `**/*.test.ts`. For each pattern where the old rule matched discovered files that the new rule does not match, fallow prints one warning on stderr. The warning names the field, the pattern, the count of files and the `**` rewrite. `--quiet` hides it, and the JSON output does not change. An `ignorePatterns` exception (`!`) gets no warning, because a file that the exception no longer lifts is not discovered. Globs that match package names or import specifiers (`ignoreDependencies`, `ignoreUnresolvedImports`, `publicPackages`) do not change: there a `*` still matches `/`, so `@scope/*` and `@*` keep their match.
- **MCP `production: false` is an explicit opt-out on both routes** (2026-10-15): a tool call with `production: false` now passes `--no-production` when it runs the CLI, so a config with `production: true` no longer turns production mode back on for that call. The typed route already treated `false` this way. Omit the parameter to keep the config value.
- **MCP calls stop on a client cancel** (2026-10-15): a `notifications/cancelled` for a running tool call now kills its subprocess tree, or sets the cancellation flag of its in-process analysis. The client gets no response for a cancelled request, as the MCP specification requires. The server uses the code `FALLOW_MCP_CANCELLED` only internally, and no client receives it. A typed call that reaches its deadline still returns `FALLOW_MCP_API_TIMEOUT`, and its analysis now stops at the next stage boundary instead of running to the end.
- **`fallow mutation` and the `mutation` config section** (2026-10-13): a new opt-in command. All changes are additive:
  - Three new root kinds: `mutation` (`fallow mutation --format json`), `mutation-plan` (`--plan`) and `mutation-inspect` (`fallow mutation inspect`). Each has its own `schema_version`, starting at `"1"`. No other envelope changes.
  - A new verdict document (`MutationVerdictInput`, `schema_version` `"1"`) for `--verdicts <file>`. Each entry has `review_key` (the `mutant_id`), `verdict: "equivalent"` and an optional `note`. Unknown fields fail the document with exit code 2.
  - Exit codes: `0` by default, also when mutants survive. `1` only when `--min-score` or `mutation.minScore` is set and the score is lower. `2` for invalid input and for execution errors, for example a dirty worktree without `--allow-dirty`, a missing runtime, or a companion file with a wrong digest. A run in which baseline failures leave each mutant without a test result (no `killed`, `timeout`, `survived` or `flaky` mutant, and no `pending` mutant) also exits `2`, with `FALLOW_MUTATION_BASELINE_FAILED` and the first failure and its message in the error. Its `--format json` stdout is the error envelope. The report is in `last-report.json` and in the `-o` file, and `help` gives the paths. When the run cannot save `last-report.json` and has no `-o`, stdout gets the report and the error goes to stderr. A run whose run-path self-check fails exits `2` with `FALLOW_MUTATION_RUNNER_FAILED` before the first mutant runs.
  - A new optional top-level config key `mutation` with `runner`, `operators`, `minScore` and `concurrency`. The section rejects unknown keys. It does not change the detection digest of dead-code findings. The side-effect override is the `--allow-side-effects` flag only; the config rejects `allowSideEffects`.
  - Bare `fallow`, `audit`, `health`, the gates, SARIF, CodeClimate, LSP, the GitHub Action and the GitLab template never run mutation testing.
  - `summary.score` covers the executed mutants only: `(killed + timeout) / (killed + timeout + survived)`. `no_coverage` mutants are not in the score. The new `summary.coverage` reports them apart: `covered / (covered + no_coverage)` over the whole plan. `covered` counts each executed mutant with a covering test and each `pending` mutant that a passing dry-run test covers. A `pending` mutant that no dry-run test covers is `no_coverage`, so a run that `--max-mutants` caps reports the coverage of the full run. `equivalent` and `pruned` mutants never count. Both are fractions from 0 to 1. `--min-score` and `mutation.minScore` compare the score in percent, so a run with only `no_coverage` mutants has a `null` score and exits `0` when it has no baseline failure.
  - `runner` is absent, not `null`, when no companion started. `runner.notes` is an optional list of runner facts; `typecheck-not-run` says that the run did not execute the Vitest type-check pass. `verdicts` is absent when the run read no verdict document.
  - `baseline_failures[]` entries add the optional `mutant_ids` list. A covering test that does not pass in the dry run of a restarted companion is a baseline failure of that companion. Each listed mutant ran with its other covering tests. A mutant with no covering test left is `runtime_error`, and its `errors[]` entry names the mutant.
  - Each run saves its JSON report to `<cache dir>/mutation/last-report.json`. `fallow mutation inspect` reads that file when `--report` is absent. The file is a cache entry, not a contract path.

- **`clone_families[]` has one order on every surface** (2026-10-13): the families are ordered by their `files` set. Before, `fallow audit`, `fallow duplication --changed-since` and `fallow duplication --baseline` ordered them by `total_duplicated_lines`, and the other surfaces used the file set. The `suggestions[]` of a family now follow the order of its `groups[]`, and two `mirrored_directories[]` entries with the same `total_lines` are ordered by `dir_a`, then `dir_b`. The family set, the fields and the values do not change, so no `schema_version` moves. A consumer that pinned the old positional order should key on `files` instead.
- **Change coupling and change dispersion in `health`** (2026-10-12): the churn `git log` pass now reads the commit id (`%H`), and the churn cache moves to version 8, which keeps the commit id of each event. A version 7 cache is rejected and rebuilt once. One cache entry now serves every window that it covers: a 12 month entry serves a 6 month request, so `health` and target churn do not overwrite each other's entry. The new value `resolve_hidden_coupling` joins the required `targets[].category` enum, so every envelope that embeds the health contract bumps: health 11 to 12, audit 12 to 13, combined 13 to 14 and audit brief 12 to 13. All other changes are additive optional fields:
  - `hotspots[]` entries add the optional `median_files_per_commit` and `median_lines_per_commit`. They are the medians over the commits that changed the file, counting analyzed files only. A commit with more analyzed files than `health.changeCoupling.maxFilesPerCommit` (default 30) is not counted. Both are absent when the history has no commit ids, for example imported churn without the `commit` field.
  - The `change_coupling` object lists hidden pairs: two files that change together while no import or re-export chain connects them. It is present when the hotspots section ran and the run read git history. A pair needs 5 commits on each file, 5 shared commits and a coupling degree of at least 0.3 (the Code Maat defaults); `health.changeCoupling` changes these thresholds. `pairs` is cut to `--top`, and `total_pairs` keeps the full count. `sections` adds the open-set token `change-coupling`.
  - Change coupling, change dispersion and hotspots use 12 months of history by default. Set `--since` to change the window for all three.
  - A shallow clone, or a window with fewer analyzed commits than `minRevisions`, gives an empty `pairs` list and the new `workspace_diagnostics[]` kind `change-coupling-skipped` with `cause` `shallow-clone` or `too-few-commits`. The kind answers `degrades_analysis: false`.
  - A strong pair (degree at least 0.5) adds the `hidden_coupling` factor to the refactoring targets of both files. A file that no existing target rule claims becomes a target with the new category `resolve_hidden_coupling` and the `evidence.co_change_partners` list. The new rule runs after all existing rules, so an existing target keeps its category and its baseline key.
  - With `--group-by`, `change_coupling` stays at the root of the grouped envelope. No group carries it.
  - A health baseline saved before this change has no `resolve_hidden_coupling` target. A run against that baseline reports these targets as new. Save the baseline again to accept them.
  - `health.changeCoupling.maxFilesPerCommit` must be from 2 to 1000 and `minDegree` must be from 0 to 1. A value out of range fails the config load with exit code 2.
  - `fallow audit --brief` adds `impact_closure.co_change_gap[]` when a changed file has a hidden partner that the diff does not touch. It applies `health.ignore` and the workspace filter, lists at most 10 gaps with the highest degree first, and adds `impact_closure.co_change_gap_count` with the full count. It is advisory and never gates. The review brief routing now reads the same cached churn pass over 12 months, where it read an uncached 1 year pass before.
  - The `fallow-churn/v1` import accepts the optional `commit` field. Events with the same `commit` form one commit for change coupling and change dispersion.
  - The health score does not change.

- **`fallow fix` checks each edit before it writes** (2026-11-21): `fix` applies its planned source edits to the text and drops each edit after which the file does not parse, a kept member is lost, a kept enum value changes, a used name loses its declaration, an import stays without its export list, or an export that other code uses is gone. A dropped edit has no entry in the `fixes` array, and the human output prints a `Kept <path>:<line>` line on stderr. The JSON shape does not change: no new `type`, field or `skip_reason`. Visible changes: `fix` removes the whole declaration of an enum whose members are all unused only when the enum itself is an unused export; an imported enum keeps an empty body. `fix` removes the `export` of each overload signature together with the implementation (TS2383); a type or an interface with the name of an unused value keeps its `export`. The human output prints no `Would remove` or `Removed` line for a dropped edit. The language server quick fix and the CI `suggestion` blocks use the same check.
- **Unused exports in generated files and in shadcn/ui folders carry a config action** (issue #4912): an `unused_exports` or `unused_types` finding in a generated file now has `auto_fixable: false` on its `remove-export` action, with the reason in `note`, and it has no `suppress-line` action. The finding also has an `add-to-config` action with `config_key: "ignoreExports"` and a rule for the file. An `unused_exports` finding in a shadcn/ui folder (the `ui` alias of a `components.json` with the shadcn/ui schema) has an `add-to-config` action with a rule for the folder; its other actions do not change. Both `add-to-config` actions have `auto_fixable: false`. No finding is hidden, and counts do not change. A consumer that expects only `remove-export` and `suppress-line` on an unused export must accept the new action. The human report prints one hint with the config entry for each group of 3 findings or more.
- **`fallow fix` keeps a generated file** (issue #4912): `fix` no longer removes an unused export in a generated file, because the generator writes the file again. A file is generated when its path or its leading comment marks it (`@generated`, or `Generated by <tool>. Do not edit.`). The file is a `skipped` entry with `skip_reason: "generated_source"` and `help`. The skip is intentional: it is not counted in `skipped` or `total_fixed`, and it does not change the exit code. A consumer that treats an unknown `skip_reason` as a failure must add this value.
- **`fallow fix` keeps an export that a hidden import needs** (2026-12-29): `fix` now also withholds a removal when an unreachable file reads the export, or when an unresolved path alias can name it. Each such removal is a `remove_export` entry with `applied: false`, `skipped: true`, `skip_reason: "kept_import"` and a `help` text that names the file. `skipped_kept_imports` counts it. An unreachable file with a named import no longer holds back the other removals of the source file with `skip_reason: "post_edit_check"`. The skip `low_confidence_unresolved_imports` now also applies when a rule severity, a suppression comment or a diff hides the unresolved import. An entry of `ignoreUnresolvedImports` still prevents that file skip. The `dead-code` report, the exit codes and `schema_version` do not change.
- **`fallow fix` removes the unread import of an export that it removes** (issue #5822): the analysis does not count an import binding that its file never reads as a use, so the export that it names can be unused. When `fix` removes that export, it now also edits the importing file: it removes the binding, or the full import declaration when no binding is left. When `fix` cannot remove the binding, it keeps the export. Each such export is a `remove_export` entry with `applied: false`, `skipped: true`, `skip_reason: "kept_import"` and `help`. The new top-level counter `skipped_kept_imports` is always present and is `0` when nothing was withheld. The entry is not counted in `skipped` or `total_fixed`, and it does not change the exit code. Additive under the optional-field rule: `schema_version` does not change.
- **`fallow fix --production` keeps an export that a test-side file imports** (issue #5251): a production run excludes test, story, fixture and bench files, the `production.ignore` globs and the support-only entry files, so an export that only these files import is reported unused. The finding stays, because production code does not use the export. Its `remove-export` action stays `actions[0]` with the same type, but it now has `auto_fixable: false` and the reason in `note` when a file of the excluded set imports the export. A file counts when an entry point of the non-production graph reaches it and a production exclude pattern or a `production.ignore` glob matches it, or when no runtime entry point reaches it (for example a file that only a support entry seeds). An unreachable file does not count. The `unused_exports[]` and `unused_types[]` findings gain the optional field `test_importers`: `files` lists up to 5 root-relative paths, sorted, and `remaining` gives the number of other importing files. The field is absent outside production mode and when no such file imports the export. `fix --production` withholds the removal: each such export is a `remove_export` entry with `applied: false`, `skipped: true`, `skip_reason: "test_importers"` and `help`. The new top-level counter `skipped_test_importers` is always present and is `0` when nothing was withheld. The entry is not counted in `skipped` or `total_fixed`, and it does not change the exit code. The editor quick fix that removes the `export` keyword is not offered for such a finding, also for an unused type that a test imports. `fix` removes no unused type, so it has no entry for one. To find the importers, a production run with unused exports also builds the graph without production mode, and keeps its caches in the `test-side-scan` folder of the cache directory. Additive under the optional-field rule: `schema_version` does not change. A consumer that plans against the presence of the `remove-export` action must read `auto_fixable`.
- **`fallow fix` reports an export that its shared declaration holds back** (issue #4659): `fix` no longer removes the `export` keyword of a declaration that exports more than one name (`export const { a, b } = x;`, `export const [a, b] = x;`, `export const a = 1, b = 2;`) while one of these names is in use. Each withheld removal is a `remove_export` entry with `applied: false`, `skipped: true`, `skip_reason: "shared_declaration_in_use"` and `help`. The new top-level counter `skipped_shared_declarations` is always present and is `0` when nothing was withheld. The entry is not counted in `skipped` or `total_fixed`, and it does not change the exit code. Additive: a consumer that reads `fixes[]` by `type` sees one more `skip_reason` value on the withheld `remove_export` shape.
- **`fallow fix` reports an export that a kept re-export holds back** (issue #4636): `fix` no longer removes the `export` of a declaration while a re-export that it keeps still names it. Each withheld removal is a `remove_export` entry with `applied: false`, `skipped: true`, `skip_reason: "kept_re_export"` and `help`. The new top-level counter `skipped_kept_re_exports` is always present and is `0` when nothing was withheld. The entry is not counted in `skipped` or `total_fixed`, and it does not change the exit code. Additive: a consumer that reads `fixes[]` by `type` sees one more `remove_export` shape, with the `skipped` flag that each withheld entry already carries.
- **Export and member findings of unused files are hidden** (2026-10-08): when the report lists a file as an unused file, `dead-code`, `check`, bare `fallow`, `audit`, the MCP tools, the Node bindings and the editor diagnostics no longer report the `unused_exports`, `unused_types`, `unused_class_members` and `unused_enum_members` findings in that file. Deleting the file removes them. A `fallow-ignore-file unused-file` comment on a file also hides the export and member findings of that file. When a rule selection without unused files (for example `--unused-exports` alone, or the MCP `rules` list), a scope, an `ignoreFindings` pattern or an `off` rule removes the file from the report, nothing in that file is hidden. Other finding kinds in the file stay. The JSON envelope adds the optional integer `cascade_hidden`, the number of hidden findings, after the scope and the rules and before a baseline. It is absent when it is zero. The grouped envelope (`--group-by`) carries it at its root, and no group carries it. SARIF carries the same count as `cascadeHidden` in the run `properties`, and markdown adds one line that names it. Both are absent when the count is zero. The CodeClimate, compact and GitHub annotation formats do not carry the count. The grouped markdown does not carry it. `summary` and `total_findings` count only the reported findings. The vital signs (`dead_export_pct` and `counts.dead_exports`), the health score and the trend snapshots count the hidden findings, so standalone `health` and bare `fallow` give the same values with and without `--show-cascade`. A regression baseline saved by an older version counts the hidden findings, so it has more headroom after the upgrade. Save it again with `--save-regression-baseline`. `fix` does not offer a fix for a hidden finding. A baseline entry for a hidden finding is not stale, and `baselines prune` keeps it. A baseline saved while findings are hidden does not contain them. With `--changed-since`, `cascade_hidden` counts only the findings in the scoped files. `--show-cascade`, the `showCascade` config key, the MCP `show_cascade` parameter of `analyze`, `check_changed`, `audit`, the combined tool, `fix_preview` and `fix_apply`, and the Node `showCascade` option restore the old report. In the CLI, the rule filters now run before the rule pass, as in the programmatic runtime. The order does not change which findings a run reports.
- **`fallow architecture` and deprecated `dead-code` structure flags** (2026-10-07): `fallow architecture` reports circular dependencies, re-export cycles, package cycles, boundary violations (with boundary coverage and forbidden calls) and rule-pack policy violations. It runs the `dead-code` analysis with these rules selected. Its JSON output has `kind: "architecture"` (with `--group-by`: `architecture-grouped`) and its own `schema_version`, `ARCHITECTURE_SCHEMA_VERSION` (1). The body is the `dead-code` body: the same arrays, finding ids, actions, exit codes, `gate_outcomes` and severities. The architecture body is the dead-code body, so a change to that shared body bumps `CHECK_SCHEMA_VERSION` and `ARCHITECTURE_SCHEMA_VERSION` together. `next_steps[].command`, the `--explain` URL in `_meta.docs` and the `_meta.rules` list name only `architecture`. A baseline that `fallow architecture --save-baseline` writes is a dead-code baseline and keeps `kind: "dead-code"`; `fallow architecture` and `fallow dead-code` read each other's baselines. `fallow report --from` renders the `architecture` and `architecture-grouped` envelopes in every format. The programmatic surfaces are `fallow_api::run_architecture`, the Node binding `detectArchitecture` and the MCP tool `check_architecture`, which return the same envelope. `detectCircularDependencies`, `detectBoundaryViolations` and the MCP `analyze` tool keep `kind: "dead-code"`. `--cycles`, `--boundaries` and `--policy` select one kind. The `dead-code` flags `--circular-deps`, `--re-export-cycles`, `--package-cycles`, `--boundary-violations` and `--policy-violations` are deprecated aliases. They keep working throughout v3. `fallow dead-code` keeps reporting these findings by default throughout v3; the next major version moves them to `fallow architecture` only. Its JSON, SARIF, CodeClimate, compact and markdown output do not change. Its human output adds one stderr line that points to `fallow architecture` when it reports such a finding. Bare `fallow` human output shows these findings in an "Architecture" category inside the "Dead Code" section, after the other dead-code categories, with and without `--quiet`; its machine-readable output does not change. The `--summary` rows now include "Policy violations", which the total already counted. Audit, the health score, `fix`, config keys, rule packs and the existing MCP tool names do not change; MCP adds the `check_architecture` tool.

- **`health --group-by --top N` truncates per group** (2026-10-01): before, `--top` cut the project findings, hotspots and targets first, and the groups were filtered from the cut lists. A small group could show no finding or hotspot. Now each group applies `--top` to its own complete lists (findings, hotspots, targets, file scores), so `groups[].findings` and the other group arrays can hold more entries in total than before. `groups[].functions_above_threshold` still counts the rendered group findings. The project-level arrays and summary do not change.
- **`health --save-snapshot --trend` reads the baseline first** (2026-10-01): the snapshot is now saved after the trend baseline is read and after the grouping is built. A run that saves to `.fallow/snapshots/` and asks for a trend in the same call compares against the previous snapshot, not against its own.
- **Workspace package baselines.** `workspaces.changedSince` maps exact,
  project-relative workspace roots to Git refs. It scopes source findings in
  `check`, `dead-code`, `duplication`, those sections of a combined report, and
  editor diagnostics, including editor inline complexity. It does not scope
  `health` or `security`, alone or in a combined report, and `audit` never
  reads it. Unlisted packages and root files remain in full scope. An explicit
  global changed-since ref takes precedence. JSON reports expose applied refs
  through an optional `package_baselines[]` array of
  `{ workspace_root, reference }` rows; the LSP sends the same rows as
  `packageBaselines`. `request_outcomes` gains the open-set name
  `package-baselines` (`affects: scope`): `applied` when the map scoped the
  run, and `not-applied` with the reason `unknown-workspace`, `git-failed`,
  `git-missing`, or `not-a-repository` when the map stood down and the report
  covers every package in full scope. Both additions are absent without a
  package map, so no `schema_version` changes. A run that the map narrowed
  reports `package-baselines` in `baseline_staleness.scope_reasons` and in
  `finding_id_query.inconclusive_reasons`; both sets are open. The global
  `--no-package-baselines` flag, the programmatic `noPackageBaselines` option
  and the MCP `no_package_baselines` parameter of `analyze` and `find_duplication`
  turn the map off for one run. `package-baselines` is a removable channel: the
  `recheck-baseline` next step appends `--no-package-baselines`, and the GitHub
  Action and the GitLab template add the flag to their unscoped baseline
  re-read. Saving a dead-code baseline under the map warns that the file is
  partial. A dead-code baseline file saved from a narrowed run records the
  run's `scope_reasons` in an additive optional `scope_reasons` array, and a
  wider run that loads it prints a warning. `FALLOW_PACKAGE_BASELINES=false`
  and the VS Code setting `fallow.packageBaselines` (LSP initialization option
  `packageBaselines`) turn the map off as well.

- **`--fail-on-findings` and `--ci` fail `duplication` on clone groups.** Before,
  `fallow duplication` accepted both flags and exited 0 when it found clone groups,
  and so did bare `fallow --only duplication --fail-on-findings`. Only `--threshold`
  and `--fail-on-stale-baseline` could fail a `duplication` run. Now, with one of
  these flags, `duplication` and the duplication section of bare `fallow` exit 1 in every
  output format when at least one clone group remains after the baseline and
  suppression filters. The `gate_outcomes` entry `duplication-findings`
  states the same verdict. Without these flags, the default severity is `warn`.
  In v4, `--fail-on-findings` also fails the audit verdict on counted warnings.

  Migration: a CI job that runs `fallow duplication --ci` now fails when the
  project has clone groups. To keep a job that only reports, remove the flag,
  or use `--format sarif --quiet` in place of `--ci`. To fail only above a
  level of duplication, use `--threshold` without `--fail-on-findings`. The
  GitHub Action and the GitLab template use the same rule as the CLI.
  With the default `warn` severity, set `fail-on-findings: true` or
  `FALLOW_FAIL_ON_FINDINGS: "true"` to fail on a clone group.

- **The audit new-only gate compares dead-code findings by canonical key and count.**
  `fallow audit` keys each dead-code finding with the canonical key that the
  `finding_id` and the dead-code baseline use. Before, the keys of unlisted
  dependencies, pnpm catalog entries, groups and references, dependency
  overrides and misplaced directives held lines, and the key of a stale
  suppression held the reason text. A line shift above these findings made
  them introduced. Now they stay inherited. The keys also compare by count: a
  new second finding with the key of an inherited finding is introduced, where
  before it was inherited. An unlisted-dependency finding is keyed by the
  package. In v3, a new import site of a package that the base already
  reported stayed inherited; in v4 (#7971), audit also compares caller files
  and package script names so a new caller in a changed file counts as
  introduced while a net-zero move or script rename stays inherited. The base
  snapshot cache moves to version 10, so an old cached base is computed again.
- **`--fail-on-findings` and `--ci` fail bare `fallow` in every output format.**
  `--help` says that `--fail-on-findings` exits 1 when issues are found, and
  that `--ci` is equal to `--format sarif --fail-on-findings --quiet`. Before,
  bare `fallow` in a machine format (`json`, `sarif`, `codeclimate`,
  `github-annotations`, `github-summary`, `pr-comment-github`,
  `pr-comment-gitlab`, `review-github` and `review-gitlab`) exited 0 on
  error-severity findings, also with one of these flags. `fallow --ci`
  therefore never failed a CI job on findings. Now, with one of these flags,
  bare `fallow` exits 1 in every output format when one of these
  `gate_outcomes` entries fails:
  - `error-severity-findings`,
  - `health-findings`,
  - `duplication-threshold`,
  - `duplication-findings` (added later, see the `duplication` entry above).

  These entries now report `enforced: true` with the flag, so the envelope
  and the exit code state the same verdict. Without the flag, nothing
  changes: human, `compact` and `markdown` exit 1 on findings, the machine
  formats exit 0, and the three entries report `enforced: false`.

  Migration: a CI job that runs bare `fallow --ci`, or bare `fallow` with
  `--fail-on-findings` and a machine format, now fails when the project has
  error-severity findings. To keep a job that only reports, remove the flag,
  or use `--format sarif --quiet` in place of `--ci`. The GitHub Action and
  the GitLab template pass `--fail-on-findings` when `fail-on-findings` or
  `FALLOW_FAIL_ON_FINDINGS` is true. An explicit duplication threshold stays
  active when you disable default findings gates.

- **A project symlink must not lead a write out of the project, into Git
  metadata or into installed packages.** The save and report flags, `viz
  --out`, the cache writers, `fallow fix` and the setup commands (`init`,
  `hooks install`, `agent install`, `migrate`, `rule-pack init`,
  `coverage setup`, `ci-template`) now refuse a write through a symlink in
  the project when the link resolves into a `.git` directory, into the Git
  directory that a `.git` file names, or into a `node_modules` directory.
  This applies also when the target stays below the project root. A direct
  path into `.git`, such as the hook that `hooks install --target git`
  writes, is not a link and keeps working. For the save and report flags
  and `viz --out`:
  - A symlink in the project root or its Git work tree must resolve inside
    the root or the allowed work tree. A path through such a link to the CI
    workspace, a temp directory or a device is refused. The same path
    without the link is still allowed.
  - A symlink outside the project may lead anywhere that the other rules
    allow, but not into a `.git` or `node_modules` directory, and not into
    the Git directory or common Git directory of the root, also when that
    directory is outside the work tree (`git init --separate-git-dir`, or a
    worktree of a bare repository). When the root is in a submodule, the Git
    directories of each superproject are protected too. A `.git` file that
    fallow cannot read or that names no Git directory makes each link
    target count as protected. For example,
    `--output-file /tmp/r.json` is refused when `/tmp/r.json` is a link to
    a file in `.git`.
  - A character device or named pipe stays allowed only when the path that
    the user gives reaches it without such a link. Another file that is not
    a regular file, such as a socket, is refused.
  - Each existing path component is resolved in turn, so a symlink after a
    `..` is resolved too. A component that cannot be read for a reason
    other than "not found" fails the write.
  - `viz --out` is checked with the save and report flags, before the
    analysis runs. A `viz --out` path outside the root, its Git work tree
    and the temp directories is refused.
  - A link into the Git directory of a worktree inside a bare repository is
    refused. The files of the worktree itself stay writable.

  A cache directory that is not below the root, but is below a work tree of
  the same repository as the root, is checked from the top of that work
  tree. A work tree counts when its `.git` entry has the same common Git
  directory as the root: the main checkout, a linked worktree, a submodule,
  or a worktree of a bare repository. When more than one counts, the
  lowest one that is not reached through a symlink is the top, so a link
  in a worktree inside the main checkout cannot lead up into the main
  checkout. This covers the cache of the checkout when `audit --staged`
  runs in a temporary worktree. The base snapshot cache of `audit --staged`
  is checked from the checkout that the run starts in.

  A `..` in a cache path is resolved on disk, so
  `FALLOW_CACHE_DIR=../shared` from a subdirectory root writes into the
  work tree, and a link before the `..` is still checked. A configured
  `cache.dir` is ignored when a part of it names `.git` in any case, with
  trailing dots or spaces, with a `:` (an NTFS stream), or as
  `git~<digits>` (an 8.3 short name).

  A `rule-pack init --config` with an absolute path inside the root or its
  Git work tree gets the same link check as a relative path. A refusal of a
  save or report flag or of `viz --out` exits 2. A cache write is skipped
  with a warning that names the reason, and `fallow fix` reports the file
  as failed. No envelope field changes, and no `schema_version` moves.

  These link setups worked before and are now refused:
  - A `.fallow` link to a folder in `/tmp` or another temp directory. The
    run prints the cache note and does not use the cache.
  - A `.fallow` link into `node_modules`, such as
    `node_modules/.cache/fallow`. The run prints the cache note.
  - `FALLOW_CACHE_DIR` or `cache.dir` through a symlink in the checkout,
    above a subdirectory root. The cache write is skipped with a warning.
  - A project with no `.git` of its own inside a dotfiles repository at
    `HOME`: the home repository then counts as the checkout. A symlink below
    `HOME` on the path of a cache folder there, or on the path of a save or
    report file, must resolve inside the project root or that repository.

- **Save flags write only into the project and the temp directories.**
  `--save-baseline`, `--save-regression-baseline` and `--save-snapshot` now
  exit 2 with an error document, before the analysis runs, when the file
  they write resolves outside all of these directories:
  - the project root,
  - the Git work tree that contains the root, but only when the working
    directory is inside that work tree too,
  - `GITHUB_WORKSPACE` and GitLab `CI_PROJECT_DIR`, when they are set
    (added later, see the CI workspace entry below),
  - `RUNNER_TEMP`, when it is set,
  - the system temp directory,
  - `/tmp` on every Unix (added later, see the `/tmp` entry above).

  Before, the file was written wherever the path pointed, for example
  `--save-baseline ../outside.json`. The check covers an explicit path and
  the default destinations: a bare `--save-snapshot` writes into
  `<root>/.fallow/snapshots`, and a bare `--save-regression-baseline`
  rewrites the config file (the `--config` path, the discovered config file,
  or a new `.fallowrc.json` in the root). The discovered config file is the
  file fallow reads for the project, so the Git work tree of the root counts
  for it even when the working directory is outside that tree. So a committed
  `.fallow` or config symlink that points outside these directories, dangling
  or not, now fails the save with exit 2. Symlinks are resolved on both sides before the
  compare, so `/var` and `/private/var` on macOS match. When the working
  directory or the root cannot be resolved, a save fails with exit 2. The
  MCP `save_baseline`, `save_regression_baseline` and `save_snapshot`
  parameters pass the path to the CLI, so the same rule applies there and
  such a call returns a tool error with `exit_code: 2`. A relative path still
  resolves against the working directory (for MCP, the working directory of
  the server), so the matching read flag (`--baseline`,
  `--regression-baseline`) finds the file as before. The work-tree condition
  keeps a monorepo job working that runs from the repository root with
  `--root packages/app`, and it keeps a Git repository at `$HOME` from
  allowing every home path to a run started outside it. The temp directories
  keep a CI job working that saves into `${{ runner.temp }}`. The check runs
  before the analysis, and each write checks the resolved path again right
  before it happens (see the next entry). Read paths do not change. No
  envelope field changes, and no `schema_version` moves.

- **Report files follow the save-path rule, and the cache stays in the
  project.** `--output-file` and `--sarif-file` now exit 2 with an error
  document, before the analysis runs, when the file resolves outside the
  directories that the save flags allow. Before, they wrote wherever the path
  pointed. An existing character device or named pipe is still allowed for
  every save and report flag, because a write to it cannot create a file:
  `-o /dev/null` and process substitution keep working, and
  `--sarif-file /dev/stdout` (which resolves to `/dev/fd/N`) keeps working
  when stdout is a pipe or a terminal. When stdout is redirected to a regular
  file, `/dev/stdout` resolves to that file (on macOS and on Linux), and the
  directory rule applies to it: a file outside the allowed directories is
  rejected. The device or pipe is opened without following a symlink, and
  the opened handle must still be a device or a pipe. Every save or report
  write now resolves the path again right before the write and fails when it
  is outside those directories. The write does not follow a symlink at the
  final component (on Unix the open call refuses the link; elsewhere the path
  is checked just before the open), and it fails when a parent directory
  changed while fallow created the missing ones. This narrows the window for
  a path component that another local user swaps for a symlink, from the
  whole analysis to the moment of the write. It does not remove the window:
  an intermediate directory swapped between the last parent check and the
  open is still followed, and on Windows the final check and the open are two
  steps. When the default cache directory `<root>/.fallow` resolves outside
  these directories, for example through a committed symlink, the run does
  not use the cache and prints one note on stderr. The run does not fail.
  `FALLOW_CACHE_DIR`, `cache.dir` and `--no-cache` keep their meaning. No
  envelope field changes, and no `schema_version` moves.

- **The CI workspace is an allowed write directory.** Besides the project
  root, its Git work tree, `RUNNER_TEMP`, the system temp directory and
  `/tmp`, the save and report flags may write into `GITHUB_WORKSPACE` and GitLab
  `CI_PROJECT_DIR` when they are set. Both are resolved before the compare,
  the same as `RUNNER_TEMP`. This keeps the GitHub Action layout working
  where `actions/checkout` uses `path: app` and the Action uses `root: app`:
  the job runs from the workspace, which is outside the Git work tree of the
  root, and writes `fallow-results.sarif` and a relative `save-baseline`
  there.

- **`duplication` and `health` reject `--sarif-file`.** Both accepted the flag and
  wrote no SARIF file. They now exit 2 with an error document that points to
  `--format sarif --output-file`, the same as the baseline flags on a
  subcommand without a baseline.

- **Subcommands without a baseline reject the global baseline flags.**
  `--baseline` and `--save-baseline` are global flags, so every subcommand
  accepts them. Only bare `fallow`, `dead-code`,
  `architecture`, `duplication` and `health` use them. Before, the other subcommands ignored the
  flags and a run exited 0, so a caller could think that a baseline took
  effect. These subcommands now exit 2 with an error document before they do
  any work: `watch`, `fix`, `list`, `workspaces`, `inspect`, `trace`,
  `trace-error`, `guard`, `decision-surface`, `explain`, `suppressions`,
  `flags`, `impact`, `viz`, `init`, `agent`, `hooks`,
  `audit-cache`, `recommend`, `migrate`, `config`, `config-schema`,
  `plugin-schema`, `plugin-check`, `rule-pack`,
  `type-aware`, `ci`, `ci-template`, `report`, `coverage`, `license`,
  `telemetry` and `schema`. `audit`, `security`, `doctor` and `similar-code`
  already rejected the flags and keep their own messages. The message names
  the subcommands that use the flags, and the per-analysis baseline flags of
  `fallow audit`. The GitHub Action and the GitLab template now reject the
  `baseline` and `save-baseline` inputs (`FALLOW_BASELINE` and
  `FALLOW_SAVE_BASELINE`) on `command: fix` before the run, as they already
  do on `audit`. A `FALLOW_BASELINE` or `FALLOW_SAVE_BASELINE` that is set in
  the top-level `variables` of a GitLab pipeline, or as a project CI/CD
  variable, reaches every fallow job, so a separate `FALLOW_COMMAND: fix` job
  now fails; clear the two variables in that job. No envelope field changes,
  and no `schema_version` moves.
- **`baseline_staleness.saved_by` names the command that wrote a foreign
  baseline.** No v4 run writes this member, because v4 exits 2 for such a file.
  See [Baseline files in v4](#baseline-files-in-v4-2026-12-23).
  In v3, the member is an additive optional STRING beside
  `unrecognised_format`, on every carrier of `baseline_staleness` (`dead-code`,
  `duplication`, `health`, the bare combined run and each `audit` section). It is
  present only when `unrecognised_format` is true and the file names a writer
  that this version knows, in its top-level `kind`. The values today are
  `dead-code`, `dupes` and `health`. Treat the value set as OPEN: a later
  release can add a writer, so read an unknown value as "another command". The
  member is absent, never null, on this command's own baseline, on an empty
  file, on a baseline saved before `kind` existed and on a `kind` token that
  this version does not know. The CLI computes it one time per loaded baseline
  and uses the same value for the stderr note and the gate line, so they cannot
  disagree. The stderr note for an unknown `kind` token now uses the hedged
  wording, where it quoted the token before. The GitHub Action publishes it as
  the new `baseline-saved-by` output and names the writer in its log line, gate
  line and job summary. The GitLab template names it in its log line and gate
  line. The sticky comment, the MR note and the MCP `warnings` sentence name it
  too. No `schema_version` moves.

- **The GitHub Action rejects a control character in the `baseline` input.**
  A `baseline` value with an ASCII control character, for example a newline,
  now stops the analyze step with exit 2 and an `::error::` line, as the
  `changed-since` and `diff-file` inputs already did. The `baseline_path`
  output of the internal analyze step now uses the `name<<delimiter` form of
  `$GITHUB_OUTPUT`. The public action output `baseline-path` keeps the same
  value. The branded token step now also writes `FALLOW_TOKEN_BRANDED` and
  `FALLOW_TOKEN_FALLBACK_REASON` (empty for a branded token) to
  `$GITHUB_ENV`. These names are internal to the action and can change.

- **Every machine envelope states its default verdict in `gate_outcomes`.**
  The JSON envelopes of `dead-code`, `check`, `health`, `security`, `audit`
  and bare `fallow` (grouped and ungrouped) now always carry
  `gate_outcomes`, with the default exit rule of the command in it, also
  when no flag armed a gate. Before, the object was absent unless a flag or
  config armed a gate, so a JSON reader could not tell a failing run from a
  passing one without the exit code. No exit code changes: bare `fallow` in
  a machine format still exits 0 for findings, and its default rules report
  `enforced: false`. (A later change makes `--fail-on-findings` and `--ci`
  enforce these rules on bare `fallow`: see the `--fail-on-findings` entry
  above.) A script that reads the presence of `gate_outcomes` as
  "a gate was armed" must read the entries instead. The consumer rule is
  unchanged: a gate fails the build when `status` is `fail` AND `enforced` is
  true. The GitHub Action and the GitLab template treat `health-findings`
  like `error-severity-findings`: the count gate owns it, so it adds no log
  line. The action outputs `gates-failed` and `gates-passed`, the GitLab
  dotenv `FALLOW_GATES_FAILED` and `FALLOW_GATES_PASSED`, and the job-summary
  `Gates:` line now list the default rule on every run. A step that checks
  `gates-failed != ''` now also matches a run with findings and
  `findings-gate: false`. Such a step must read the gate names it wants, or
  the `enforced` member in the envelope. `fallow report --from` and the pull-request decision surface now show
  a line or a row for the default rule, and the MCP tools that wrap the CLI
  add a `warnings` sentence when it fails. The duplication section always
  includes `duplication-findings`.
- **Bare `fallow` applies duplication and health baselines.** Bare `fallow`
  reads `baselines.duplication` and `baselines.health` from the config, and
  applies them as `duplication --baseline` and `health --baseline` do. Version 3
  also accepted a flag for each file on a bare run. Version 4 removed these
  flags: see "Baselines of a bare run in v4" above.
  The combined JSON carries `baseline_staleness` in its `duplication` section and
  in its `health` section `summary` when the baseline loaded. In v4, the object
  is at the root, keyed by section name.
  `--fail-on-stale-baseline` on a bare run now judges every loaded baseline,
  not only the dead-code one, and `gate_outcomes["stale-baseline"]` reports
  `fail` when any of them tripped.

- **A per-file `overrides` entry decides the exit code of three manifest
  rules.** An `overrides` entry for `package.json` or `pnpm-workspace.yaml`
  can set the severity of `unused-dependency-overrides`,
  `misconfigured-dependency-overrides` and `empty-catalog-groups`. The exit
  code of `fallow dead-code` and `check`, and the `--gate all` verdict of
  `fallow audit`, now use that severity. Before, they used the base `rules`.
  The `--gate new-only` verdict already used the override. Two results
  change. A run with an
  override to `warn` over a base `error` now exits 0. A run with an override
  to `error` over a base `warn` for a dependency-override rule now exits 1.
  The findings do not change. To keep the old exit code, set the severity in
  the base `rules` and remove the `overrides` entry for that rule.

- **`fallow dead-code --file` hides a duplicate export that only ignored
  files hold.** `ignoreFindings` hides a `duplicate-exports` finding only
  when every file that exports the name matches. After `--file`, the finding
  keeps only the files that you name. When every one of these files matches
  `ignoreFindings`, the finding is now hidden, as `--changed-since` and
  `--workspace` already did. Before, `--file` showed it. The JSON field and
  the finding shape do not change. A script that counted this finding after
  `--file` now counts one less.

- **`fallow audit` reports dependency findings only when their manifest
  changed.** A dependency-level finding (an unused, type-only, test-only or
  misplaced dependency, or an unused catalog entry) belongs to the
  `package.json` or the catalog file that declares it. Audit now keeps such a
  finding only when the changeset touches that file, for the root manifest
  and for each workspace package manifest. Before, audit reported every
  dependency finding of the project, as inherited or as introduced, because
  `--changed-since` keeps dependency findings whatever changed. The rule
  applies to the base snapshot too. One result changes: when a source edit
  makes a dependency unused and the manifest does not change, audit does not
  report the finding, and the `new-only` gate does not fail on it. Before, the
  finding had no base key, so audit marked it as introduced and the gate
  failed. `fallow dead-code --changed-since` does not change: it still
  reports dependency findings for the whole project. The MCP `audit` tool and
  `fallow_engine::programmatic::run_audit` now run the same audit as the CLI, so they give the
  same result, and they follow renamed files the same way. The typed
  `base_snapshot` now holds the keys of the base run scoped to the changed
  files and the pre-rename paths, with the rename remap and the dependency
  scope applied. No field is renamed, retyped, or added, and no
  `schema_version` moves. A CI script that counted dependency findings in the
  audit output sees fewer of them. Run `fallow dead-code` to see every
  dependency finding.

- **Agent-facing JSON now applies `rules` and per-path `overrides[].rules`.**
  The programmatic runtime behind the MCP `analyze` and `check_changed` tools,
  the audit sub-analyses, Code Mode's combined run, and the Node bindings
  resolved effective severities nowhere, so a finding on a path whose override
  turned its rule off was reported there while `fallow dead-code` and the editor
  suppressed it. All of them now run the same engine pass the CLI runs. A
  consumer that relied on the wider result set sees those findings disappear;
  turning the rule back on for the path restores them. The default severities
  apply there too: a project with no config no longer sees findings for rules
  that default to off, such as `private-type-leaks`, in the programmatic
  payload, which is what the CLI has always shown. The MCP `decision_surface`
  tool resolves its base snapshot with the head configuration, as `fallow
  decision-surface` does, so a rule flipped on in the change under review does
  not frame a decision for an edge that already existed at base. Separately,
  `fallow dead-code --type-aware` now applies
  the pass again after type-aware reconciliation, so a private-type leak that
  only the semantic pass discovers is subject to an override on its path just
  like a syntactic one. No field is renamed, retyped, or added, and no
  `schema_version` moves.

- **Security finding IDs include the anchor column.** The shared JSON,
  visualization and security SARIF identity hashes rule, normalized relative
  path, line and column. The old rule/path/line tuple merged distinct sinks on
  the same line, which also made their verifier verdicts ambiguous. Security
  SARIF names the corrected algorithm `fallowSecurity/v2` and does not emit the
  old `fallowSecurity/v1` key. Other fingerprint families are unchanged.
  Every security ID changes on upgrade. Regenerate candidates and their
  verdicts together, and refresh ID-based evaluation labels. Historical
  candidate/verdict pairs remain usable together; do not remap their verdicts
  to new candidates by path and line alone. Stored review history does not
  transfer automatically, and security alerts may close and reopen once.
  This identity correction changes no JSON field shape or envelope version.

- **Every SARIF result in one run now carries its own
  `partialFingerprints` value.** GitHub code scanning treats that value as
  alert identity, so two results sharing one were shown as a single alert and
  the second finding was never surfaced. The value was rule id plus URI plus a
  normalized source snippet, which is identical for two findings of the same
  rule on the same line: every re-export in a one-line barrel, every member of
  a one-line enum, and every dependency in a compact `package.json` collapsed
  into one alert. CodeClimate never had this, because it keys a dependency on
  the package name. Two things changed. The 1-based start column now takes part
  in the value, next to the snippet, exactly as it already did on the path with
  no snippet; the line still does not, so a finding that an edit above it moves
  keeps its identity and no triaged alert reopens. And a dependency result now
  reports the column of its own key inside the manifest line instead of a
  constant `1`, which is both what makes the fingerprints differ and a more
  accurate location for the annotation GitHub renders. A run-level pass then
  guarantees the property outright: where two results still compute the same
  value, such as a file that declares the same export twice with byte-identical
  text, the first keeps the value it computed and each repeat mixes in its
  occurrence index. Consumers that stored fingerprints from an earlier version
  see each affected alert close and reopen once; the format, the keys, and the
  16-hex shape are unchanged, and no `schema_version` moves. In a `package.json`
  written on one line a dependency's snippet is the whole file, so editing any
  dependency there still moves the others' fingerprints; a manifest with one
  dependency per line, which is what every package manager writes, is
  unaffected.

- **`fallow fix --format json` reports the manifest of a `remove_dependency`
  entry as a project-relative path.** The entry's `file` field carried the
  absolute path of `package.json` on the machine that ran the analysis, while
  the sibling `remove_export` entries in the same `fixes` array carried a
  project-relative `path`, so one array mixed two path spaces and an agent
  following fallow's project-root-relative output contract read a location that
  does not exist on its side. `file` is now root-relative with forward slashes
  on every platform, matching `remove_export`, the catalog fixers, and the
  `Would remove` / `Kept` stderr lines. Applied, dry-run, and withheld entries
  all changed together. A manifest outside the project root keeps its full
  path, since it has no relative form. No key was added or removed and no field
  changed type, so no `schema_version` moves; a consumer that fed `file`
  straight to the filesystem should join it to the project root first, as it
  already does for `remove_export`.

- **`fallow trace` gained a second question: `--path <FROM> <TO>`.** The
  symbol positional is now optional and mutually exclusive with `--path`, which
  reports the shortest chain of imports by which one module reaches another. It
  is an additive `kind: "trace"` payload carrying its own
  `schema_version: "1"`, independent of the other (unversioned) trace shapes,
  and it is reachable over MCP as `trace_import_path`. Two answers are not
  errors and both report `hops: 0`: an unreachable pair (`reachable: false`)
  and the same module on both sides (`reachable: true`), so a consumer must
  branch on `reachable`, never on the hop count. Type-only hops are reported
  with `type_only: true` rather than skipped. Equal-length routes resolve to
  the lexicographically smallest file-id sequence, so the JSON is byte-identical
  across runs. Only an endpoint that is not a module in the graph exits 2.

- **`fallow trace-error [FILE|-]` is a new command.** It reads a runtime stack
  trace from a file or from stdin (`-`, or no argument), recognises the
  V8 / Node `at name (file:line:col)` form and the SpiderMonkey /
  JavaScriptCore `name@file:line:col` form, and resolves each frame's
  identifier against the module graph. It is an additive
  `kind: "trace-error"` payload carrying its own `schema_version: "1"`,
  independent of the other trace shapes, and it adds one value to the typed
  root `kind` set; no existing envelope moves. Every frame read stays in
  `frames[]` in input order with an `origin` of `in_project`, `node_modules`
  or `out_of_corpus`, and a `resolution` of `resolved`, `ambiguous`,
  `not_found` or `not_attempted`. A frame matching several definitions is
  `ambiguous` and lists all of them rather than choosing one; a frame matching
  none is `not_found` rather than absent; a frame the graph was never asked
  about (a dependency, a runtime internal, generated bundle output, or a frame
  with no identifier to look up) is `not_attempted`. `counts` publishes the
  per-outcome totals, and both
  `resolved + ambiguous + not_found + not_attempted` and
  `in_project + node_modules + out_of_corpus` equal `counts.frames`, so a
  consumer can verify nothing was dropped. No source maps are read: a frame
  inside `dist/`, `build/`, `out/` or `.next/` that matches no analysed module
  reports that reason instead of being rebound through a map that may be
  stale. An empty trace, and a trace in which nothing is recognised as a frame,
  are ANSWERS: both exit 0 with `frames: []`, the latter reporting the lines it
  could not read in `counts.unparsed_lines`. Only unreadable input, input over
  the 1 MiB limit, or a failed analysis exits 2. An absolute frame path is
  resolved against the project root with symlinks followed on both sides, so a
  project reached through a symlink (macOS `/tmp`, a checkout linked into
  place) resolves the same frames as the canonical spelling; a path that does
  not exist is never rewritten. A `resolved` frame whose own line sits at a
  different declaration in the same file carries `line_mismatch: true` and says
  which declaration in `reason`, because the look-up matches on the identifier
  alone. Human output prints `counts.frames_omitted` and
  `counts.unparsed_lines` on the counts line whenever they are non-zero, so
  `--quiet` cannot make a capped trace look complete or an unrecognised input
  look empty. The same resolution is available over MCP as the `trace_error`
  tool, which takes the trace text in `trace` and reports `source: "mcp"`
  unless the caller names one.

- **One selector parser answers for every `FILE:SYMBOL` address.**
  `inspect --symbol`, `trace <target>`, `check --trace` and
  `check --symbol-impact` each carried their own split, and the emptiness guard
  had drifted: `check --trace ":"` and `check --trace "src/a.ts:"` used to parse
  into empty halves and fail later with `export or member '' not found in ''`.
  They now fail up front with the format diagnosis. The exit code is 2 either
  way, so only the message changed. Selectors still split on the LAST colon, so
  Windows drive letters and workspace-qualified paths keep theirs, and surviving
  halves are still passed through verbatim.

- **`workspace_diagnostics[]` has a stable order.** Analysis-stage diagnostics
  (`boundaries-not-configured`, `rule-packs-not-configured`,
  `source-read-failure` and the rest of the non-walk kinds) are recorded from a
  parallel detector pool, so their arrival order followed the thread schedule:
  the same command over the same commit emitted them in a different order at
  one worker than at eight. They are now ordered by path, then kind, then
  message, at the single point every consumer reads them. The list that a
  section captured from its own discovery walk keeps its meaningful order and
  still comes first. A consumer that pinned the old positional order should key
  on `kind` and `path` instead.

- **The three analysis caches change format together, so the first run after
  upgrading is cold.** The extraction cache moves to version 289, the duplication
  token cache to 13, and the graph cache to 50. Entries in the extraction cache
  now carry the inode change time beside the modification time, record whether
  complexity was actually extracted, record what a degraded parse produced, and
  are keyed on the root-relative path with the root stored in the header. The
  graph cache keys its manifest on file content rather than modification time
  and records the project root. Relocation reuses extraction entries but rebuilds
  the graph, whose retained paths are absolute.
  Older framed blobs are refused on version; older unframed blobs report a
  decode failure and are rebuilt. Nothing about the cache
  location, the `cache` config field, or `--no-cache` changes. Two consequences
  are worth naming: extraction entries in a warm tree copied with `cp -Rp` to a
  sibling path are reused instead of reparsed. On Windows, where the inode
  change time is unavailable, the metadata-only fast path is disabled and every entry is read
  and content-hashed before it is reused.

- **Churn is measured against the commit, not the wall clock.** Recency
  weighting, ownership staleness, and the churn window used to read the system
  clock at three separate points, so `weighted_commits` drifted on every run and
  `stale_days` flipped its fixed thresholds (the 90 day half-life, owner-active,
  drift minimum file age) as the day rolled over. All three now resolve one
  reference instant per run from HEAD's committer timestamp, and the window is
  passed to git as an absolute `--after=@<epoch>` instead of a phrase git
  re-resolved against the wall clock. Two runs over one commit now produce the
  same churn-derived numbers on any machine. Set `FALLOW_CLOCK_EPOCH` to pin the
  instant explicitly; imported churn (`--churn-file`) in a non-git project has no
  commit to read and warns that it fell back to the wall clock. The future
  timestamp guards on imported events deliberately stay on the wall clock, so a
  valid event is never rejected for being newer than an old HEAD. The on-disk
  churn cache moves to version 6: it is keyed on the window duration rather than
  a resolved date, and a warm load prunes to the same cutoff a cold `git log`
  applies, so a cache minted months ago no longer reports history a fresh run
  excludes. Older caches are discarded and rebuilt on first run.

- **Impact store version 8 records the worktree for pending gates and resolved findings.**
  When Fallow imports an old in-repository store, it knows which worktree owns
  its history. Shared stores through version 7 have no record of that worktree.
  Fallow keeps their existing resolution credits and starts a new pending gate
  on the next failure. A store keeps pending failures for up to 200 worktrees.
  When a new failure fills the store beyond that limit, the oldest pending
  failure from another worktree expires. The containment total starts with the
  events that the old store retained. Each new containment adds to that total
  after the event list fills. The public Impact report stays at schema version 2.

- **`fallow project impact` records which gate produced a run.** The local store keeps
  the `--gate-marker` value the installed gates pass (`agent`, `pre-commit`,
  `ci`) instead of only a boolean, so the report can say where your gate runs
  come from. `fallow project impact --format json` gains an optional `gate_runs` object
  with a run count per source, and the human report gains one line naming the
  non-zero sources. Both are counted over the recorded runs the store still
  holds, the same bounded window `record_count` reports, so they are a floor
  rather than a lifetime total: the store keeps a bounded number of runs and
  drops the oldest, and `gate_runs` is absent when no run in that window
  carries a gate source, which is not the same as no gate ever having run.
  Additive optional under the rule above, so `ImpactReport` stays at
  `schema_version` 2. The
  on-disk store moves to schema 7: a record written by an older fallow carries
  `gate: true`, which reads back as the `unknown` source (it was a gate run
  whose origin was never stored), and `gate: false` reads back as no gate run
  at all. The store is local, never leaves the machine, and is never written in
  CI, so these counts are run provenance and not an adoption measure. An older
  fallow reading a schema 7 store degrades the way it always has: the
  statusline reports the store as written by a newer build rather than as off.

- **An older fallow does not write an Impact store that a newer fallow wrote.**
  When the local store has a `schema_version` above the version this build
  supports, every write path leaves the file unchanged. `fallow project impact enable`,
  `fallow project impact disable`, and `fallow init --decline` exit with code 2 and an
  error that names the store schema and the fallow version of the newest
  record. An audit or combined run does not record and logs the same message.
  The periodic digest does not appear. Reads (`fallow project impact`, `fallow project impact
  status`, the statusline) stay best-effort. Before this change, an older
  build rewrote the store through its own typed model and dropped every field
  it did not know. Refusal is safer than a round trip of unknown keys, because
  a newer schema can also change the meaning or the shape of a known field.

- **An Impact change that cannot be saved is an error, and a damaged store is
  not overwritten.** `fallow project impact enable`, `fallow project impact disable`, `fallow
  impact default on|off`, and `fallow init --decline` exit with code 2 and an
  error when the change cannot be saved: no user config folder resolves, or the
  write fails. `fallow project impact reset` exits with code 2 when it cannot remove a
  store file. Before, they printed success. A store
  that cannot be read or does not parse stops `fallow project impact disable`, `fallow
  init --decline`, the record of a run, and the periodic digest, and the file
  stays unchanged. `fallow project impact enable` still replaces a store that does not
  parse, and `fallow project impact reset` removes each store. `fallow project impact reset`
  and `fallow project impact reset --all` leave a marker file `<project_key>.migrated`
  next to the store, so the history of an old in-repo `.fallow/impact.json` is
  not imported again. `fallow project impact reset --all` no longer removes the
  `impact` folder: the lock files and the markers stay. `fallow project impact` and the
  statusline show the old in-repo history without a write, and the first change
  of the store saves the import. The import takes the history and the counters
  only: the opt-in, the onboarding answer and the digest time stay unset, and
  a `.fallow/impact.json` that Git tracks is not imported. `fallow project impact --all` counts each store that a
  newer fallow wrote in `unreadable_count`, and the statusline reports the
  newer-fallow state for a newer store with a changed field shape. The store
  schema version and the JSON output do not change. An older fallow ignores the
  marker file and can import the in-repo history again after a reset.

- **`code_execute` bounds the value a snippet returns, not only the fallow JSON
  it reads.** `max_output_bytes` previously capped host-call output alone, and
  any snippet result was returned whole with `ok:true`. The serialized result is
  now measured against the same number: a larger one is refused with `ok:false`
  and reported through the additive `truncated`, `result_bytes`, and
  `result_preview` fields instead of being returned, so a snippet that used to
  hand back an entire report now fails and has to return a projection. A thrown
  error message is clamped the same way, at `max_output_bytes` or 4096 bytes,
  whichever is larger, and reported with `truncated` and `error_bytes`. A
  `fallow.all` fan-out also shares one output budget rather than giving each
  element the whole of it. The `schema_version` does not
  change: every new field is optional and appears only when it applies. A
  caller that wants the old headroom can raise `max_output_bytes`, which accepts up to 4000000. The `calls[]` trace is bounded too, at
  `limits.max_recorded_calls` entries: a memo hit spends no budget, so a
  snippet looping one cached call used to grow the response without limit
  while every documented limit still reported as respected. Past the bound the
  host calls still run and still return, only their trace entries are dropped,
  and the additive `calls_omitted` field reports how many.

- **A referenced `tsconfig.json` without `include` or `files` no longer claims
  every file** ([#2436](https://github.com/fallow-rs/fallow/pull/2436)). When
  fallow follows project `references`, such a config now applies only to files
  under its own directory, matching tsc's `**/*` default scope. Its `paths`
  aliases previously leaked repository-wide, so an import that only resolved
  through that leak now produces an `unresolved-import` finding, which is
  error severity by default and fails `--fail-on-findings`; a file reachable
  only through such an import may now be reported as unused. Give the
  subdirectory config an explicit `include`, or move the shared aliases to a
  config whose directory contains the importing files. Root and workspace
  configs are unaffected because the root is an ancestor of every file.

- **A strict run fails on findings the override path used to let through**
  ([#2445](https://github.com/fallow-rs/fallow/issues/2445)). When a config
  contains any per-path `overrides` entry, the exit code is decided by
  per-file severity resolution. That path never consulted import-direction
  boundary violations, and it started from unpromoted base rules, so
  `--fail-on-findings` and `--ci` could exit 0 on an error-severity
  `boundary-violation` and on every `warn`-severity finding. Both are fixed,
  which means a pipeline with overrides that passed on an earlier v3 can now
  exit 1 without any config or code change. The findings themselves are
  unchanged; only the exit code is. To keep the previous outcome, set the rule
  to `off` rather than `warn`, or drop the strict flag for that job.

- **Review brief schema 9 replaces the duplicated blast-radius list with a
  count, a capped sample, and a directory rollup.** The `audit-brief` envelope
  shared by `fallow audit --brief --format json` and `fallow review --format
  json`, and the brief digest embedded in the review walkthrough guide, used to
  carry the impact closure's affected-but-not-in-diff paths TWICE, in full:
  `graph_facts.reachable_from` was a verbatim clone of
  `impact_closure.affected_not_shown`, and neither was capped. On a
  single-file change to a mid-sized project the two lists together were more
  than half the envelope, dwarfing the judgement payload the brief exists to
  deliver.

  `graph_facts.reachable_from` is REMOVED. Stage 1 keeps `exports_added`,
  `api_width_delta`, and `boundaries_touched`; the blast radius belongs to
  Stage 3, which now owns both its magnitude and its paths. Consumers reading
  `graph_facts.reachable_from` read `impact_closure` instead.

  `impact_closure` gains three fields and caps one. `affected_count` is the
  FULL number of affected-but-not-in-diff files, computed before any capping,
  so the magnitude is never understated. `affected_not_shown` is now a capped,
  path-sorted SAMPLE of at most 10 paths: it is a prefix of the sorted set, so
  it clusters in whichever directory sorts first and must not be used to
  enumerate the blast radius or to infer its shape. `affected_by_dir` is the
  shape: the affected files rolled up by parent directory as `{ dir, count }`
  rows, heaviest directory first with the directory path breaking ties, at most
  25 rows, with `affected_by_dir_omitted` counting the lighter directories that
  did not fit. Every row's `count` is exact.

  Nothing that ranks or gates moved. The decision surface reads its blast
  metric from the uncapped engine closure, not from this envelope, so decisions,
  ranks, verdicts, and exit codes are unchanged. The human brief and the human
  walkthrough report `affected_count`, so their counts are unchanged too, and
  the human brief additionally names the heaviest directory with its exact
  share. That line routes a reader to `--format json` only when nothing was
  omitted from `affected_by_dir`; past the rollup cap it says how many of the
  remaining directories the JSON actually carries. `coordination_gap`
  is untouched and uncapped; it is not a subset of `affected_not_shown`,
  because the gap deliberately skips story and test consumers that the affected
  set counts. To reconstruct the full affected set, run
  `fallow dead-code --impact-closure <path>` once per changed file and union the
  results: that flag seeds from a single file, so no single command reproduces
  the changeset-wide union.

  Consumers that pinned `schema_version` to 8 must accept 9.

- **Review brief schema 8 adds author actions, test adjacency, independent
  slices, and dependency decisions.** All additive. A `--walkthrough-file`
  judgment may carry `action` (`block`, `address`, `consider`, `fyi`); any
  other value is rejected with `reason: "invalid-action"`, and accepted
  judgments echo `action` next to `agent_framing`. The guide's `agent_schema`
  gains `action_vocabulary` and `concern_vocabulary`; `direction.units[]`
  gains an optional `test_adjacency` (`none`, `untouched`, `changed`);
  `partition` gains `independent_slices`; `deltas` gains `dependency_added`
  and `dependency_major_bumped`. The `dependency` decision category, reserved
  since the decision surface shipped, now produces decisions from changed
  `package.json` manifests. Consumers that pinned `schema_version` to 7 must
  accept 8.

- **Source files a built-in discovery ignore pattern removed now report a
  diagnostic** ([#2638](https://github.com/fallow-rs/fallow/issues/2638)).
  Source discovery has always dropped files matching its built-in ignore
  patterns (`**/dist/**`, `**/build/**`, `**/coverage/**`, the four
  minified-bundle globs); the drop was silent, so pointing fallow at a
  directory one of them matches returned a clean report with exit 0. The walk
  now records one `excluded-by-default-ignore` workspace diagnostic per
  excluding pattern, carrying that pattern verbatim, an exact `file_count`, a
  `directory_count`, and a `path` anchored at the directory that lost the most
  files. Discovery is unchanged: no file is newly analyzed and no file is newly
  skipped. Files a project's own `ignorePatterns` also matched are attributed to
  nothing, a gitignored tree never reaches the walk and counts zero, and
  `**/node_modules/**` is never reported at all. The kind is not a
  `source_never_analyzed` kind, so no finding gains a `reachability_caveat` and
  no `fallow fix` action is withheld. Human output is unchanged unless
  `--explain-skipped` is passed, with one exception: a run that discovered no
  source files at all while a built-in pattern excluded some now says so on
  stderr, on `check`, `dead-code`, `audit` and the default run, because the
  alternative is a green result that is misleading. That line states the two
  facts it measured and joins them with a period ("No source files were
  analyzed. The built-in ignore pattern `**/build/**` excluded 3 files"); it
  does not claim the pattern is the reason the run was empty, because
  `--production` and the other skips can empty a file list on their own. SARIF,
  CodeClimate, compact, and badge output carry no workspace diagnostic and are
  unchanged. The new kind moves no `schema_version` under the open-set exception
  for `workspace_diagnostics[].kind` documented above.

- **Hidden directories that hold source files now report a diagnostic**
  ([#461](https://github.com/fallow-rs/fallow/issues/461)). Source discovery has
  always skipped dot-prefixed directories outside a small convention allowlist;
  the skip was silent. It now records a `skipped-source-dotdir` workspace
  diagnostic and one aggregated stderr note when a skipped directory holds
  source files the project has not excluded. Traversal is unchanged: no
  directory is newly analyzed and no directory is newly skipped. "Not excluded"
  matches what the run would analyze, so a directory whose contents are
  gitignored, matched by `ignorePatterns`, or (on a `--production` run) excluded
  as test or story files stays silent, and so do generated tool output
  directories and non-git VCS metadata. The new kind moves no `schema_version`
  under the open-set exception for `workspace_diagnostics[].kind` documented
  above; a consumer validating against a pinned older schema copy should move
  to the schema shipped with the version it runs.

- **`.pnpm` is no longer auto-scoped into discovery from a `package.json`
  script** ([#461](https://github.com/fallow-rs/fallow/issues/461)). `.pnpm` was
  missing from the script-scope denylist while `.pnpm-store` was present, so a
  script argument such as `node .pnpm/tool/bin.mjs` pulled that directory into
  source discovery. It now behaves like every other package-manager state
  directory: the files leave the discovered set, and no `skipped-source-dotdir`
  advisory replaces them, because a denylisted directory never earns one. A
  repository that tracks source under a root-level `.pnpm` and relied on the
  script reference to reach it loses those findings; move the files or add the
  directory to a traversed location. The `node_modules/.pnpm` shape is not
  observable either way, since the built-in `node_modules` exclusion already
  dominates there.

- **A `package.json` script reference now scopes the directory it names, not
  the name anywhere in the tree**
  ([#461](https://github.com/fallow-rs/fallow/issues/461)). A script argument
  such as `node .tools/.private/build.mjs` made `.tools` and `.private`
  traversable wherever either name appeared, so an unrelated
  `packages/web/.private` was pulled into discovery by a script that never
  referenced it. The inferred scope is now the exact root-relative path the
  script named, so the example admits `.tools` and `.tools/.private` only.
  Directories that were reached only through the name match leave the
  discovered set and their findings disappear. They earn a
  `skipped-source-dotdir` advisory when they hold source, so the loss is
  visible rather than silent. Plugin-contributed conventions are unaffected: a
  framework's `.client` and `.server` still match at any depth under the
  package that activates the plugin, because the plugin declares a convention
  rather than a location.

- **More generated-output and VCS directories are excluded from script
  scoping** ([#461](https://github.com/fallow-rs/fallow/issues/461)). The
  script-scope denylist covered the build caches of one framework generation.
  It now also covers `.angular`, `.astro`, `.contentlayer`, `.expo`,
  `.react-router`, `.rollup.cache`, `.sst`, `.swc`, `.tanstack`, `.velite`,
  `.vinxi`, `.wrangler`, `.wxt`, `.yalc`, and the `.hg`, `.jj`, and `.svn`
  metadata trees. A script argument pointing into one of these no longer pulls
  it into source discovery, so machine-written output and VCS object stores
  stay out of the analyzed set. A repository that kept first-party source under
  one of these names and relied on a script reference to reach it loses those
  findings; move the files to a traversed location.

- **Trace evidence is reachability-aware and lane-complete**
  ([#2390](https://github.com/fallow-rs/fallow/issues/2390)). This supersedes
  the remaining #2371 caveats documented below. `is_used` now agrees with the
  dead-code verdict when every direct consumer is unreachable, declaration
  merges use the declaration group that dead-code credits, and a star-export
  collision returns ambiguity rather than ordinary unused or not-found output.
  The trace root adds optional `direct_references_by_namespace` evidence so
  type and value references can be inspected without changing the existing
  selected `namespace` field or silently redefining its totals. Type-aware
  proof no longer treats an import or re-export declaration as a read and no
  longer suppresses a finding with unreachable-only, re-export-only, or
  different-declaration evidence. These are additive fields and evidence
  corrections on the unversioned trace contract, so no trace schema version
  moves. Consumers should prefer the explicit ambiguity payload and per-lane
  evidence over deriving a verdict from `direct_references.length`.

- **Programmatic workspace diagnostics belong to the run that produced them**
  ([#2392](https://github.com/fallow-rs/fallow/issues/2392),
  [#2394](https://github.com/fallow-rs/fallow/issues/2394), and
  [#2396](https://github.com/fallow-rs/fallow/issues/2396)). This supersedes
  the #2366 process-registry behavior described above. Analysis-owning
  dead-code, check, health, duplication, and security envelopes carry only their
  stage-owned root-relative diagnostics. Project-info, workspace-listing, and
  duplicate-list surfaces do not inherit analysis-stage diagnostics from an
  earlier call in the same process. Security full, summary, survivors, and
  blind-spots roots add an optional `workspace_diagnostics` field that remains
  absent when empty. The new Bun lockfile and shadowed-resolution diagnostic
  kinds are additive. No schema version moves under the additive-field policy.

- **Export traces first exposed the namespace that credits the declaration**
  ([#2371](https://github.com/fallow-rs/fallow/issues/2371)). This historical
  change made `trace_export` fall back from the preferred lane to the other
  lane when both resolved to the same binding, and added the optional
  `namespace` and `owner_namespace` fields across trace, inspect, CLI, and MCP
  output. The initial implementation did not yet reconcile unreachable
  consumers, every legal cross-lane declaration merge, or checker evidence
  with the graph verdict. Those limitations are superseded by #2390 above:
  only reachable references credit `is_used`, legal declaration merges share
  their declaration group, and type-aware proof cannot refute a finding with
  unreachable-only, re-export-only, or different-declaration evidence.
  `semantic.target.namespace` continues to name the declaration lane and can
  differ from the root crediting `namespace`. The added fields remain optional
  in the schema, and the unversioned trace roots remain compatible.

- **Type-aware semantic gap reasons use wire protocol 7 and semantic schema version 3.** The new required `SemanticOmission.reason_code` enum value is not ignorable by a protocol 6 reader, so exact-version companion pairing now uses wire protocol 7. Every versioned JSON root that can embed that contract also bumps: audit 9 to 10, coverage analyze 1 to 2, health 10 to 11, duplication CLI 8 to 9 and programmatic 2 to 3, dead-code flat and grouped 8 to 9, per-project and cross-repo impact 1 to 2, security full and summary 7 to 8, combined 10 to 11, and audit brief 6 to 7. Unversioned trace and inspect roots are unchanged.

- **Export traces select namespaces deterministically.** `trace_export` now selects the Value namespace when a module exposes the same name as both a value and a type, falling back to Type only when no Value binding exists. Produced JSON carries the additive `namespace` field (`"value"` or `"type"`), including through the API and MCP adapters; the schema keeps it optional so consumers can still accept older payloads. Previously selection could depend on reference counts and named re-export declaration order, and consumers could not identify which namespace was traced.

- **Declarations behind an ambiguous `export *` are no longer reported as unused** ([#2263](https://github.com/fallow-rs/fallow/issues/2263)). When two different star sources of a barrel supply the same name, the barrel exports nothing under that name (ECMA-262 ResolveExport returns `ambiguous`), so no importer can credit the declarations that feed it. Those declarations used to appear as unused-export and unused-type findings in every source file that declared the colliding name, which pointed at the sources for a mistake that lives in the barrel. They are now suppressed until the collision is resolved, in both the value namespace and the type namespace, the latter covering `export type *` sources colliding over `class` or `enum` declarations. Sibling exports in the same files are unaffected. Scripts that counted unused-export findings on such a project will see fewer, and fixing the barrel makes any genuinely dead contributor reappear. `fallow trace FILE:NAME` reports the collision itself through the additive optional `star_export_ambiguity` field ([#2262](https://github.com/fallow-rs/fallow/issues/2262)), which names the colliding origins and the namespaces involved.

- **Workspace public-API entry points require `publicPackages`** ([#2210](https://github.com/fallow-rs/fallow/pull/2210)). Every workspace package's exports-mapped modules used to become public-API entry points unconditionally, which suppressed unused-export, unused-member, and unrendered-component findings across whole monorepos. Entry-point selection now honors the existing `publicPackages` list, matching the public workspace-root selection that already honored it: with the default empty list, workspace exports are no longer implicit public API, and previously suppressed findings can start firing. Monorepos that publish workspace packages should list them in `publicPackages` to keep the suppression.

- **Health threshold-override rows are per dimension and carry a required `dimension` field** ([#2163](https://github.com/fallow-rs/fallow/issues/2163)). The health JSON schema is version 10, and the bare combined envelope that embeds the health report moves to version 10 with it; the audit envelope does not embed the health contract and is unchanged. One configured `health.thresholdOverrides` entry emits one `threshold_overrides[]` row per dimension it participates in (`complexity` for the structural ceilings `maxCyclomatic`, `maxCognitive` and `maxUnitSize`, `crap` for the `maxCrap` ceiling), so rows on the previously-documented path are no longer byte-identical and the additive-field exemption does not apply. `status` gains the value `insufficient` for an override that raises a ceiling the matched code still exceeds; that case previously emitted no row. The optional `outstanding[]` array lists the dimensions the matched unit still breaches after the override applied. Matched rows also carry the unit's optional `line` and `col` so two units that share a name in one file stay distinct, and one entry that configures only `maxUnitSize` now emits a `complexity` row when it matches instead of none; an entry scoped with `functions: ["<component>"]` reaches the synthetic Angular rollup and is reported as matched rather than `no_match`. Consumers that counted rows to count configured overrides should group on `override_index` instead. The human report's surviving-dimension suffix reads `(still breaches: ...)` where it previously read `(finding still fires on: ...)`, because a `maxUnitSize` breach keeps a unit in the large-function list without emitting a finding.

- **Duplication findings use spread-aware order and normalized fingerprints** ([#2155](https://github.com/fallow-rs/fallow/issues/2155)). Clone groups are ranked by size, occurrences, and capped directory or line spread. Formatting-only edits no longer change clone fingerprints. Existing saved baselines keep matching through a legacy raw-fingerprint fallback, while newly saved baselines use normalized keys. CLI duplication uses schema version 8 and programmatic duplication uses its independent version 2 because clone-group findings now require `spread` and `duplicated_tokens` now counts redundant copies; near-miss groups add optional `similarity`. Combined and audit output advance independently when an embedded contract changes.

- **CI-facing formats emit repository-root-relative paths when `--root` is a subdirectory** ([#1808](https://github.com/fallow-rs/fallow/pull/1808)). `codeclimate`, `review-github`, and `review-gitlab` used to address files relative to `--root`, which GitLab's Code Quality widget and the GitHub/GitLab review APIs rejected for package-subdirectory roots; they now rebase onto the git toplevel like `github-annotations`. Single-package repositories are unaffected. Wrapper scripts that prepended the offset themselves should drop that step, or pass `--report-path-prefix ''` to restore the old output. `--annotations-path-prefix` was renamed to `--report-path-prefix` with the old name kept as an alias.

## Notable behavior changes within v2

These are documented for the rare CI script that depended on the old behavior. None require a config migration.

- **`fallow health --hotspots --format json` outside a git repository now exits 0** (was exit 2). Missing git history is treated as unavailable hotspot data: the `hotspots` array is omitted (empty) and `hotspot_summary` is omitted, with a non-fatal `note: hotspot analysis skipped: no git repository found at project root` on stderr (suppressed by `--quiet`). Combined-mode `--format json` always emits exactly one JSON document on stdout regardless of git state. CI scripts that asserted exit 2 to detect "no git repo" should inspect `hotspot_summary` (absent when not analyzed, present otherwise) instead. Fixed in [#297](https://github.com/fallow-rs/fallow/pull/297).
- **`--coverage` paths now resolve relative to `--root`; `--coverage-root` must be absolute**. `fallow health --coverage relative/path.json --root sub-project/` (and the same flags on `fallow audit` or bare `fallow`) used to look for `cwd/relative/path.json`, breaking monorepo CI runs that invoke fallow from the workspace root with a sub-project `--root`. Relative `--coverage` paths now resolve under `--root` like every other project input, so the same invocation finds `sub-project/relative/path.json`. `--coverage-root` is different: it strips a prefix from paths inside the coverage data, so relative values such as `src` are rejected. Pass the absolute source prefix from the machine that generated coverage, for example `/home/runner/work/myapp`.
- **Config-sourced glob patterns are validated at load time** ([#463](https://github.com/fallow-rs/fallow/issues/463)). User-supplied globs in `entry`, `ignorePatterns`, `dynamicallyLoaded`, `duplication.ignore`, `health.ignore`, `overrides[].files`, `ignoreExports[].file`, `ignoreCatalogReferences[].consumer`, `boundaries.zones[].patterns`, and `boundaries.coverage.allowUnmatched` must be relative to the project root, may not contain `..` traversal segments, and must be syntactically valid glob patterns. Invalid patterns previously no-op'd (silently dropped at three call sites in `entry_points.rs`) or warn-and-skipped (everywhere else); they now fail at config load with exit code 2 and a message naming every offending field + pattern. Configs that silently ran with broken patterns must fix them to upgrade.
- **Invalid plugin regex patterns are hard errors** ([#513](https://github.com/fallow-rs/fallow/issues/513)). Regexes supplied by external plugin configs, including path exclusion regexes, segment exclusion regexes, and used-export path regexes, must use Rust-compatible regex syntax. Unsupported constructs such as JavaScript lookahead or lookbehind now fail plugin loading with exit code 2 instead of being skipped during matching. Plugin authors should rewrite those patterns as Rust-compatible regexes or remove the unsupported rule.

## Config format migration

The `fallow migrate` command helps migrate between config formats. When breaking config changes happen in a major version, `migrate` will be updated to handle the transition.
