# fallow GitHub Action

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

```yaml
- uses: actions/checkout@v7
  with:
    fetch-depth: 0
- uses: fallow-rs/fallow@v4
  id: fallow
  with:
    command: audit
    report-only: true
```

## Select a run

Leave `command` empty for a combined run. For a single command, use
`dead-code`, `architecture`, `duplication`, `health`, `security`, `audit` or `fix`.
Set `root` to the project directory and `config` to the configuration file.
Use `args` for extra CLI flags.
See [action.yml](../action.yml) for each input, default and output.

For `dead-code` or `architecture`, set only one of `only-rules` and
`skip-rules`. Separate names with commas. For example, set
`only-rules: cycles,policy-violation` with `command: architecture`.
For a combined run or audit, use `only-analyses` or `skip-analyses`.

### Inputs for one command

The first step exits with code 2 when you set an input that the command does
not use. The error names the input and the commands that use it. Remove the
input, or select one of those commands. An input that you do not set never
causes this error.

| Input | Commands |
|---|---|
| `fail-on-regression`, `tolerance`, `regression-baseline`, `save-regression-baseline` | combined run, `dead-code`, `architecture` |
| `only-analyses`, `skip-analyses` | combined run, `audit` |
| `gate`, `worsened`, `allow-pr-approvals`, `approve-config-changes` | `audit` |
| `security-gate` | `security` |
| `score`, `trend`, `save-snapshot`, `min-score`, `min-severity` | `health` |
| `coverage`, `coverage-root` | combined run, `health`, `audit` |
| `runtime-coverage` | `health`, `audit`, `security` |
| `save-baseline` | combined run, `dead-code`, `architecture`, `duplication`, `health` |
| `production` | combined run and each command except `security` |
| `fail-on-findings` | combined run and each command except `fix` |
| `baseline`, `fail-on-stale-baseline` | combined run and each command except `fix` and `security` |

The GitLab template has the same rule for the matching variables.

### Fix previews

The `fix` command only previews changes. Keep `dry-run: true`. The Action
exits with code 2 if you set `dry-run: false` or request approval in `args`.
Save the JSON report from the `results` output. Review the edits, then run
`fallow fix --plan <FILE>` separately on the same revision with the same
scope and policy options.

Use `changed-since` to select a base ref. The Action saves paths relative to
the project root. If `fallow report --changed-files` fails, publication of
the scoped summary or annotations stops with exit code 2.

## Results and gates

The Action and the GitLab template require report protocol 1. They read the analysis result
from `exit_code` at the root of the report. An incomplete required comparison
still fails with exit code 2 in report-only mode. A removed option with a
nonempty value, including `false` or `0`, also stops the job with exit code 2.
Remove each old setting after you set its replacement.

The fingerprint of a finding stays the same. A v4 job matches only
`fallow-fingerprint:v4:` markers. It can post a comment once more for a
finding that has only a v3 thread. Close old threads manually.

Use `results` for the JSON path. Read `findings[].severity` on individual
findings. A combined run and an audit put the findings in their sections.
Set `findings-gate: false` to keep only explicit gates active. The default
is `true`. Clone groups use the same severity as the CLI. Set
`rules.code-duplication` to `error` to fail on a clone group. Set
`fail-on-findings: true` to pass `--fail-on-findings` and promote all
warnings. The default is `false`.

Set `rules.code-duplication` to `off` to hide clone findings and skip
the findings gate and any configured duplication threshold gate.
Audit uses `introduced-clone-group` for its verdict. The setting does
not change audit, the health score or `--trace`. Use `duplication.ignore`
to exclude files from detection.

For `command: audit`, `fail-on-findings: true` fails the verdict on counted
warnings. Each finding keeps its severity. With `fail-on-findings: false`,
the Action passes no flag, so `audit.failOnFindings: true` in the config
still applies.
Keep `findings-gate: true` with `fail-on-findings: true`. The `min-severity`
gate stays active with `findings-gate: false`. Set
`fail-on-empty-analysis: true` to check for a run that analyzed no source
files. The CLI reports this gate as `empty-analysis`. Use
`fail-on-stale-baseline: true` to check the selected baseline sections.
The `gates-failed` output lists failed gates even in report-only mode.

For `command: health`, set `min-score` to check the health score. Set
`min-severity` to check complexity findings that have a rule set to `error`.
If you set both inputs, either gate can fail the job. With either input,
the Action includes complexity findings even when you select a section
such as `score: true`.

The `coverage-gaps` rule applies to the health command and the combined run.
If the rule is set to `error`, the gate fails when no test reaches a file
or export. Run `fallow health --coverage-gaps` to find the gaps.

## Removed inputs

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

## Publish results

SARIF upload uses GitHub Code Scanning. Code Scanning is available for public repositories (free, no GitHub Advanced Security needed) and for private or internal repositories with GitHub Advanced Security enabled. On a public repository the action always attempts the upload (the first upload initializes Code Scanning). on a private or internal repository without Advanced Security it warns and skips, and the job summary and primary fallow output still run.

The upload requires the job to grant `permissions: security-events: write`. Without it, `github/codeql-action/upload-sarif` fails the step. On public repositories, a missing permission fails the job. Add the permission alongside `sarif: true`.

With `sarif: true`, the v4 Action uploads these categories:

- Combined run (no `command`): `fallow/dead-code/`, `fallow/duplication/`, and `fallow/health/`.
- `command: audit`: `fallow/audit/dead-code/`, `fallow/audit/duplication/`, `fallow/audit/health/`, and `fallow/audit/diff-risk/`.
- Single-command run (`dead-code`, `duplication`, `health`, `architecture`, `security`): `fallow`.

When you upgrade from v3 with `sarif: true`, run v4 once on the default branch and then delete the old code scanning configuration (`fallow`, `fallow/dupes/`, or `fallow/audit/dupes/`) under **Security > Code scanning > Tool status** so stale alerts do not remain open. Keep `fallow` if another job runs a single command, because that job still uses it.

Inline review comments target the current PR file state (`side: RIGHT`). Findings on deleted lines are not modeled yet. fallow's diagnostics are current-state oriented in normal use.

Sticky PR comments are posted through `fallow ci post-pr-comment`, so lookup, retry, create/update, and clean-run skip policy live in Rust instead of the shell wrapper. By default, `command: security` uses the `fallow-security` marker id so its sticky comment does not overwrite an `audit` or `dead-code` comment (`fallow-results`) on the same pull request. Set `comment-id` to override the marker id.

Clean pull requests do not create a new sticky PR comment. If a previous fallow sticky comment exists, the action updates it to the clean result so stale warnings disappear.

GitHub Check Runs are posted from the typed PR decision sidecar by a dedicated `Post check run` step. Control this step with the `check-run` input:

- `auto` (default): posts a `Fallow` Check Run when `comment: true` on a `pull_request` event.
- `true`: posts a `Fallow` Check Run independently of `comment` on `pull_request`, `merge_group`, `push`, `schedule`, and `workflow_dispatch` events (skipped for `command: fix` and `command: security`). `pull_request_target` is excluded.
- `false`: disables Check Run publication even when `comment: true`.

The Check Run is `neutral` with the title `Quality gate failed` when a gate fails without a finding, for example a stale baseline. It is `neutral` with the title `No change checked` when an audit finds no changed file against its base, and with the title `Quality gate not complete` when a required step did not complete, for example a baseline that a changed-files run cannot judge. GitHub accepts `neutral` for a required check. To block the merge when a gate fails, make the workflow job the required check.

Grant `permissions: checks: write` to publish the native Check Run. without that permission (including read-only `GITHUB_TOKEN` on fork PRs) the step warns and exits 0. On public repositories with fork PRs, make the workflow job itself the required branch-protection check rather than the API-posted Check Run. The render step also writes `fallow-pr-details.json` as a CI artifact for full finding drilldown.

Set `comment-layout: gate-only` to use the native Check Run for the full result and keep the PR timeline compact.

### Annotation lifetime

With `annotations: true` (the default), the action writes findings as GitHub workflow annotations, up to `max-annotations`. GitHub attaches an annotation to the check run of one commit. The action cannot delete the annotations of an earlier run.

GitHub does not document when the **Files changed** tab hides an old annotation. A test in December 2026 showed this behavior:

| Event | Earlier annotations |
|---|---|
| A new commit, and its run finishes | Hidden |
| A re-run of all jobs of the same run | Only the latest attempt shows |
| A second workflow run on the same commit | The annotations of both runs show |

The last case occurs when a workflow starts more than one time for one commit. Examples are a `labeled` or `edited` pull request event, or a workflow with both the `push` and the `pull_request` trigger. An annotation of the first run then stays, also when the second run does not report the finding. Start the workflow one time for each commit to prevent this.

To keep the inline findings equal to the latest run, use review comments:

```yaml
permissions:
  contents: read
  pull-requests: write
steps:
  - uses: fallow-rs/fallow@v4
    with:
      review-comments: true
```

- `review-comments: true` posts review comments instead of workflow annotations or check-run annotations. The action resolves the thread of a finding that a later run does not report.
- When `review-comments: true` or `annotations: false` is set, the `Fallow` check run omits inline annotations and keeps its conclusion, summary, and gate rows.
- A pull request from a fork normally has a read-only token, so the action cannot post review comments there. It prints a warning and writes no annotations instead.

## Mutation testing

Set `mutation: true` to run `fallow mutation` before the analysis. The step runs the tests of the project, so install the dependencies in an earlier step. The default scope is the lines that the PR adds, with a time budget of `10m`.

The step `Resolve change scope` runs first. It writes one diff to `$RUNNER_TEMP/fallow-scope/`, and the mutation run, the analysis, the comment and the review all read it. When the pull request changes the resolved Fallow config of the run (including files loaded through `extends`, rule packs, and plugins) and the run compares a dead-code baseline, the analysis and the comment do not read it. Only this step gets `GH_TOKEN`. the mutation step gets no token. A PR with `auto-changed-since: false` and no `changed-since` still gets the PR diff, so the comment, the review and the `changed` mutation scope use the lines of the PR.

The comment, the review, the annotations and the job summary render the result with `fallow report --mutation-report`. The comment and the job summary get one "Mutation testing" section. Survived mutants on the changed lines are findings with the rule `fallow/mutation-survived`: rows in the **Tests** table, inline review comments and `::warning` annotations, 20 at most. The check run gets a `mutation` row, and `mutation-min-score` and `mutation-min-coverage` rows when those minimums are set. A failed mutation gate or a failed mutation run changes the aggregate conclusion from `success` to `neutral`, and never to `failure`. To block a merge on a mutation gate, use `--split-gates` and make `Fallow / mutation-min-score` or `Fallow / mutation-min-coverage` a required check.

A failed `mutation-min-score` or `mutation-min-coverage` fails the job with exit code 1 in the last step, after the comment. A tool failure, an interrupted run and a refused event fail it with exit code 2. A set minimum is always enforced. leave `mutation-min-score`, `mutation.minScore`, and `mutation.minCoverage` unset for an advisory run. The `gates-*` outputs name `mutation-min-score` and `mutation-min-coverage` when the report has those gates.

| Output | Value |
|---|---|
| `mutation-outcome` | `ok`, `skipped`, `gate-failed`, `tool-failed`, `refused` or `interrupted`. An invalid mutation input is `tool-failed`. |
| `mutation-completion` | `complete` or `partial` |
| `mutation-score` | The score in percent |
| `mutation-results` | The path of `fallow-mutation.json` |
| `mutation-report-rendered` | The v4 CLI supports mutation reports. |

The step runs only for the `pull_request`, `push`, `schedule`, `workflow_dispatch` and `merge_group` events. It refuses events such as `pull_request_target`, because they give the job the secrets of the base repository and can check out the code of a fork. The step never passes `--allow-dirty`: run code generation and build steps before the action, and commit or ignore the files that they write. A fork pull request restores the mutation cache but never saves it, so the step passes `--reach-selection off` there. See `docs/mutation-testing.md` (section CI) for the section states, the result files, the cache and the fork rules.

### Bot identity

The markdown comment keeps fallow branding intentionally light. Repository-visible identity such as avatar, bot name, checks, and richer app affordances should come from the GitHub App installation rather than from decorative markdown inside each comment.

## Scoped guardrail approvals (`command: audit`)

When a pull request intentionally weakens a Fallow config guardrail (for example lowering a rule severity, raising a threshold, or adding an entry to `ignorePatterns` or `audit.approvedDependencies`), a maintainer can approve that exact transition without disabling Fallow's guardrails.

### Pull request review directives (`allow-pr-approvals`)

Set `allow-pr-approvals: true` on `pull_request` jobs. A human collaborator with `write` or `admin` repository permission submits an `APPROVED` review on the current head commit containing one or more lines in this form:

```text
fallow-approve: .fallowrc.jsonc css-token-drift warn->off -- noisy on semantic color tokens
```

After the maintainer approves, re-run the failed job. Fallow verifies collaborator permissions through the GitHub API, ignores bots and PR authors, requires the latest decisive review state to remain `APPROVED` on the current commit SHA, and records each matched approval in the report and sticky PR comment. Any second unapproved weakening in the same diff still fails the gates.

### Standing or environment-gated approvals (`approve-config-changes`)

For solo maintainers or environment-gated workflows, pass newline-separated `<path> <key> <transition> -- <reason>` lines to `approve-config-changes` from `${{ vars.* }}` or a protected GitHub Environment (or a maintainer-triggered `workflow_dispatch` input). On `pull_request` events, the Action refuses `approve-config-changes` if the diff touches `.github/` or changed files are unavailable. Protect `.github/` with CODEOWNERS or branch rulesets, and never interpolate pull request titles or bodies into `approve-config-changes`.

For full setup and input reference, see the main repository README and the hosted CI integration docs.
