### Breaking

- **The GitHub Action and the GitLab CI template require fallow 4.** Both read
  `summary.total_findings` and the root `exit_code` from report protocol 1.
  A nonempty removed setting stops the job with exit code 2. A review can
  post a new comment for a finding with a v3 marker. The finding fingerprint
  stays the same. Close old threads manually. (Closes [#6404](https://github.com/fallow-rs/fallow/issues/6404))

Use `fallow-rs/fallow@v4` with fallow 4. The `version` input defaults to `^4`.
A project dependency does not select the CLI version. To keep fallow 3, use
`fallow-rs/fallow@v3`.

Use `only-analyses` and `skip-analyses` for analyses. Use `only-rules` and
`skip-rules` for rule codes or groups. For example, use `unused-export` for
one rule and `cycles` for the cycle group. The CLI checks each list.
Replace `command: dupes` with `command: duplication`. Use `duplication`
in analysis lists and in the config.

Replace `command: check` with `command: dead-code`. For `circular-deps`, use
`command: architecture` and `only-rules: cycles`. To run both checks, use
two steps or a combined run. Replace the three baseline inputs with
`baseline` and supply one v4 container. Remove references to the
`baseline-saved-by` and `baseline-unrecognised` outputs. The report no
longer includes these values.

Set `report-only: true` to publish findings without enforcing analysis gates.
Replace `steps.fallow.outputs.issues` with `steps.fallow.outputs.findings`
if the step ID is `fallow`. The output reads `summary.total_findings`,
which replaces `summary.total_issues`. It includes warnings. A fix plan
lists edits in `fixes` and reports zero findings.

Both CI integrations only preview fixes. Replace `dry-run: false` with
`dry-run: true` and `FALLOW_DRY_RUN=false` with `FALLOW_DRY_RUN=true`.
Remove `--yes`, `--force` and `--plan` from `args` or `FALLOW_ARGS`.
Review the saved JSON preview. Run `fallow fix --plan <FILE>` separately
with the same revision, scope and policy options.

| Removed Action input | Replacement |
|---|---|
| `issue-types` | `only-rules`. Use `boundaries` for boundary checks and `policy-violation` for policy. |
| `only` | `only-analyses` |
| `skip` | `skip-analyses` |
| `fail-on-issues` | `fail-on-findings` |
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

Use the v4 template with fallow 4. `FALLOW_VERSION` defaults to `^4`.
With `FALLOW_SKIP_INSTALL=true`, the template checks the version on `PATH`.
To keep fallow 3, use the v3 template.

Use `FALLOW_ONLY_ANALYSES` and `FALLOW_SKIP_ANALYSES` for analyses.
Use `FALLOW_ONLY_RULES` and `FALLOW_SKIP_RULES` for rule codes or groups.
For example, use `unused-export` for one rule or `cycles` for the cycle group.
Replace `FALLOW_COMMAND=dupes` with `FALLOW_COMMAND=duplication`.
Use `duplication` in analysis lists and in the config.
Read `summary.total_findings` in place of `summary.total_issues`.

Replace `FALLOW_COMMAND=check` with `FALLOW_COMMAND=dead-code`. For
`circular-deps`, use `FALLOW_COMMAND=architecture` and
`FALLOW_ONLY_RULES=cycles`. Set `FALLOW_BASELINE` to one v4 container.
Set `FALLOW_REPORT_ONLY=true` to publish findings without enforcing analysis gates.

| Removed GitLab variable | Replacement |
|---|---|
| `FALLOW_ISSUE_TYPES` | `FALLOW_ONLY_RULES`. Use `boundaries` for boundary checks and `policy-violation` for policy. |
| `FALLOW_ONLY` | `FALLOW_ONLY_ANALYSES` |
| `FALLOW_SKIP` | `FALLOW_SKIP_ANALYSES` |
| `FALLOW_FAIL_ON_ISSUES` | `FALLOW_FAIL_ON_FINDINGS` |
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

### Added

- **Filter a saved report by changed files.** Use `fallow report --from report.json --changed-files files.json --format json`.
  Supply a JSON array of paths relative to the project root. The result has
  new counts and the original exit code. The `fix` report now has `kind: "fix"`.
