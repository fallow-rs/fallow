# fallow GitHub Action

The action runs fallow in GitHub Actions and can publish job summaries, workflow annotations, sticky PR comments, inline review comments, and SARIF.

SARIF upload uses GitHub Code Scanning. Code Scanning is available for public repositories (free, no GitHub Advanced Security needed) and for private or internal repositories with GitHub Advanced Security enabled. On a public repository the action always attempts the upload (the first upload initializes Code Scanning); on a private or internal repository without Advanced Security it warns and skips, and the job summary and primary fallow output still run.

The upload requires the job to grant `permissions: security-events: write`. Without it, `github/codeql-action/upload-sarif` fails the step. On public repositories, a missing permission fails the job. Add the permission alongside `sarif: true`.

Inline review comments target the current PR file state (`side: RIGHT`). Findings on deleted lines are not modeled yet; fallow's diagnostics are current-state oriented in normal use.

Sticky PR comments are posted through `fallow ci post-pr-comment`, so lookup, retry, create/update, and clean-run skip policy live in Rust instead of the shell wrapper.

Clean pull requests do not create a new sticky PR comment. If a previous fallow sticky comment exists, the action updates it to the clean result so stale warnings disappear.

GitHub Check Runs are posted from the typed PR decision sidecar by a dedicated `Post check run` step. Control this step with the `check-run` input:

- `auto` (default): posts a `Fallow` Check Run when `comment: true` on a `pull_request` event.
- `true`: posts a `Fallow` Check Run independently of `comment` on `pull_request`, `merge_group`, `push`, `schedule`, and `workflow_dispatch` events (skipped for `command: fix` and `command: security`). `pull_request_target` is excluded.
- `false`: disables Check Run publication even when `comment: true`.

Grant `permissions: checks: write` to publish the native Check Run; without that permission (including read-only `GITHUB_TOKEN` on fork PRs) the step warns and exits 0. On public repositories with fork PRs, make the workflow job itself the required branch-protection check rather than the API-posted Check Run. The render step also writes `fallow-pr-details.json` as a CI artifact for full finding drilldown.

Set `comment-layout: gate-only` to use the native Check Run for the full result and keep the PR timeline compact.

On `pull_request`, `pull_request_target`, and `merge_group` events, `auto-changed-since: true` (default) resolves the event base SHA (`pull_request.base.sha` or `merge_group.base_sha`) automatically when `changed-since` is unset.

### Baselines

A run that loads a baseline reports how much of that baseline still matches. The baseline comes from the `baseline` input, or from the `baselines` section of the fallow config when the input is empty. The action reads that section with `fallow config`. For stale entries, the action emits a `::warning::` and repeats it in the job summary. The warning remains visible with `--quiet`.

A run scoped to changed files cannot judge a whole-project baseline. Entries outside the analyzed files would appear unmatched. On a pull request, the action re-reads the baseline over the whole project before reporting its staleness, even when the stale-baseline gate is off. The re-read keeps `production: true`, so a dead-code baseline saved with `--production` is judged in that mode.

The re-read removes narrowing and writing flags. It writes no baseline, snapshot, or SARIF, and its findings do not feed comments, annotations, or summaries. The step log reports the re-read and its wall time.

Set `fail-on-stale-baseline: true` to fail the job on a stale baseline. This gate is independent of `fail-on-issues`, so it can fail even when a clean project has no remaining issues. The gate reads `baseline_staleness.gate_trips` from the analysis output. It does not use the CLI exit code.

The action can still be unable to judge the baseline with `production: true`, `workspace`, `changed-workspaces`, or a positional path in `args`. It emits a `::warning::` when the gate was requested, or a `::notice::` otherwise.

If the installed fallow predates this feature or a command reports no staleness, the action warns without failing on the stale-baseline gate. Other gates can still fail the job. Invalid input combinations exit 2 before analysis: the gate without a baseline input or a `baselines` config key for the command (on the combined run, `health-baseline`, `dupes-baseline` or the `health` or `dupes` key is enough), or the gate with `command: fix` or `command: security`. When `fallow config` fails, the gate without a baseline input also exits 2, and the error gives the cause. An older fallow that rejects the `baselines` key fails this way.

On the combined run (empty `command`), `baseline` holds the dead-code baseline only. Pass the health baseline with `health-baseline` and the duplication baseline with `dupes-baseline`. Create them with `fallow health --save-baseline` and `fallow dupes --save-baseline`. The action reports and gates each of these baselines in the same way as `baseline`, and names the file in each step log line. A `--health-baseline` or `--dupes-baseline` flag in `args` counts as well. The job summary and the `baseline-*` outputs describe the `baseline` input only.

Do not point `baseline` and `save-baseline` at the same file. The run saves before it compares, so it replaces the reference baseline and cannot report stale entries. The action warns about this configuration.

On a pull request, the `baseline-*` outputs and job-summary line describe the whole-project re-read. As a result, `baseline-change-scoped` is `false` even when the primary analysis is scoped to changed files.

The PR comment and inline review do not include the stale-baseline warning yet.

### Gates

Each enabled gate reports its result in the analysis output. The action reads
that result and discards the CLI exit code when stdout parses as JSON. A gate
fails the job when its input is enabled, the CLI reports `fail`, and the result
is marked as enforced.

| Gate | Input that owns it |
|---|---|
| `regression` | `fail-on-regression` |
| `duplication-threshold` | `threshold` |
| `health-min-score` | `min-score` |
| `health-min-severity` | `min-severity` |
| `security` | `security-gate` |
| `stale-baseline` | `fail-on-stale-baseline` |
| `type-aware-require` | `type-aware-require` |
| `parse-error` | none: the entry exists only when `failOnParseError` in config or `--fail-on-parse-error` in `args` armed it, so an enforced failure always fails the job |
| `guardrail-weakening` | none: the entry exists only when `audit.failOnWeakening` in config or `--fail-on-weakening` in `args` armed it, so an enforced failure always fails the job |
| `error-severity-findings` | none: it is the CLI's own severity rule, reported in the outputs and never in the log |
| `audit-verdict` | `fail-on-issues`, through the count gate |

Each is independent of `fail-on-issues`, which keeps its own job: it gates on
the issue count and nothing else. `command: audit` is the exception and still
gates on its verdict through `fail-on-issues`, so an audit job with
`fail-on-issues: false` stays a reporting configuration.

For dead code, the count follows rule severity, the same as the CLI exit code.
On `dead-code`, `check`, `architecture` and the dead-code part of the combined
run, the action counts only the findings whose rule is `error`. It reads that
number from `gate_outcomes["error-severity-findings"].observed`. A finding
whose rule is `warn` stays in the `issues` output and in a `::warning::`, and
does not fail the job. Fallow 3.29.0 to 3.31.x publish the entry without
`observed`. There a `pass` status counts as 0, and a `fail` status lets every
finding count. A fallow older than 3.29.0 publishes no such entry, so there
every finding counts.

An audit that compared no changed file prints a `::warning::`, because its
`pass` verdict checked nothing. This occurs on a push to the default branch:
the run has no pull request base, and the CLI compares HEAD with itself. Run
the audit on `pull_request` events, or set `changed-since` to the ref to
compare with.

A gate that concluded `fail` without its input being set produces a
`::warning::` and never fails the job, so a flag passed through `args:` cannot
override `fail-on-issues: false`. A gate that stood down without judging the run
produces a `::warning::` when its input asked for it and a `::notice::`
otherwise. Each failing gate prints its own `::error::`. The step exits after
writing outputs and artifacts, so comments, annotations, and summaries still
run. The security gate keeps its documented exit 8 and outranks the generic 1.

The outputs `gates-failed`, `gates-warned`, `gates-skipped` and `gates-passed`
contain comma-separated gate names. A downstream step can report a result
without failing the job.

The CLI reports the default rule of the command (`error-severity-findings`,
`health-findings`, `audit-verdict`) on every run. A run with findings therefore
names that rule in `gates-failed`, also when `fail-on-issues: false` keeps the
job green. To act on one gate, read its name in these outputs. Do not treat a
non-empty `gates-failed` as a failed job.

`min-score` and `min-severity` apply to `command: health` only and are rejected
with exit 2 elsewhere. `--min-score` implies `--score`, which is a section
selector, so the action adds `--complexity` unless you selected a health section
yourself; without that the annotations, the SARIF upload and the pull-request
comment would all render empty. `target_thresholds` and `hotspot_summary` are
not restored by that. When `min-score` is set the CLI turns its own findings
rule off, and the action follows: the `fail-on-issues` count gate stands down
for that run, so the score is the only thing that decides it. That is what
`--min-score` means by "complexity findings become informational".

By default, combined mode (no `command`) leaves the duplication threshold
unenforced and reports that in the analysis output. The action warns about an
unenforced duplication gate without failing on that gate. Other gates can still
fail the job. Passing `--fail-on-issues` through `args:` can enforce the combined
threshold; the action fails on it only when its `fail-on-issues` input is true.
Use `command: dupes` to enforce the threshold directly.

On a fallow older than 3.27.0 the envelope carries no gate verdicts. The action
falls back to the fields those releases already published for `regression`,
`security`, `stale-baseline` and `type-aware-require`, and fails open with one
warning for `threshold`, `min-score` and `min-severity`, which had no field to
read. That warning appears only when the matching input is set.

### Degraded and empty analysis

A run whose findings were computed over less than the whole project reports one
`::warning::` listing the diagnostic kinds and their counts, and sets the
`analysis-degraded` output, read from the envelope root or, on `audit`, from its
`dead_code` section. A run that analyzed no source files gets a separate warning
because its clean result has no analysis evidence. It passes by default. Set
`fail-on-empty-analysis: true` to fail instead.

### Requests the run could not apply

A run asked to narrow its report (`changed-since`, or a supplied diff) and
unable to, widens instead of failing, and the report that follows is complete
and covers more than was asked for. That is reported once as a `::warning::` and
published as the `requests-unapplied` output, so a workflow can branch on it
rather than trusting a scoped review that was never scoped. Only requests that
narrow the report are listed. A request that writes a file beside the report,
such as the SARIF document, changes nothing about the report's scope, and a
failure there is reported by the SARIF warning instead.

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
  - uses: fallow-rs/fallow@v3
    with:
      review-comments: true
      check-run: false
```

- `review-comments: true` posts review comments instead of workflow annotations. The action resolves the thread of a finding that a later run does not report.
- `check-run: false` is necessary when `comment: true` is set and the job has `checks: write`. The Fallow check run otherwise holds its own annotations.
- A pull request from a fork normally has a read-only token, so the action cannot post review comments there. It prints a warning and writes no annotations instead.

### Upgrading from an earlier action

The inline `Check threshold` step moved into the analyze step. Its gates are
independent of `fail-on-issues`. Update workflows that referenced the old step
through `continue-on-error` or `steps.*.outcome`. The result is now on the
analyze step, and `gates-failed` lists the failed gates.

One stale baseline now produces two lines: the action's own advisory, from the
unscoped re-read it performs on a pull request, and the neutral gate line
`fallow report` renders into the summary and the comment from the primary
envelope. They describe different runs, which is why both exist: the advisory
judges the whole project, and the gate line reports what the scoped run
concluded, which on a pull request is that it stood down.

### Mutation testing

Set `mutation: true` to run `fallow mutation` before the analysis. The step runs the tests of the project, so install the dependencies in an earlier step. The default scope is the lines that the PR adds, with a time budget of `10m`.

The step `Resolve change scope` runs first. It writes one diff to `$RUNNER_TEMP/fallow-scope/`, and the mutation run, the analysis, the comment and the review all read it. Only this step gets `GH_TOKEN`; the mutation step gets no token. A PR with `auto-changed-since: false` and no `changed-since` still gets the PR diff, so the comment, the review and the `changed` mutation scope use the lines of the PR.

The comment, the review, the annotations and the job summary render the result with `fallow report --mutation-report`. The comment and the job summary get one "Mutation testing" section. Survived mutants on the changed lines are findings with the rule `fallow/mutation-survived`: rows in the **Tests** table, inline review comments and `::warning` annotations, 20 at most. The check run gets a `mutation` row, and `mutation-min-score` and `mutation-min-coverage` rows when those minimums are set. The aggregate conclusion does not read the gate rows. To block a merge on a mutation gate, use `--split-gates` and make `Fallow / mutation-min-score` or `Fallow / mutation-min-coverage` a required check.

A failed `mutation-min-score` or `mutation-min-coverage` fails the job with exit code 1 in the last step, after the comment. A tool failure, an interrupted run and a refused event fail it with exit code 2. A set minimum is always enforced; leave `mutation-min-score`, `mutation.minScore`, and `mutation.minCoverage` unset for an advisory run. The `gates-*` outputs name `mutation-min-score` and `mutation-min-coverage` when the report has those gates.

| Output | Value |
|---|---|
| `mutation-outcome` | `ok`, `skipped`, `gate-failed`, `tool-failed`, `refused` or `interrupted`. An invalid mutation input is `tool-failed`. |
| `mutation-completion` | `complete` or `partial` |
| `mutation-score` | The score in percent |
| `mutation-results` | The path of `fallow-mutation.json` |
| `mutation-report-rendered` | `true` when the installed fallow has `fallow report --mutation-report`, `false` otherwise |

The step has no `section` output. With a fallow that has `fallow mutation` but not `--mutation-report`, the run and the gate still work, and the job summary says that the installed fallow cannot render the results. With a fallow that has no `mutation` command, the outcome is `tool-failed`.

The step runs only for the `pull_request`, `push`, `schedule`, `workflow_dispatch` and `merge_group` events. It refuses events such as `pull_request_target`, because they give the job the secrets of the base repository and can check out the code of a fork. The step never passes `--allow-dirty`: run code generation and build steps before the action, and commit or ignore the files that they write. A fork pull request restores the mutation cache but never saves it, so the step passes `--reach-selection off` there. See `docs/mutation-testing.md` (section CI) for the section states, the result files, the cache and the fork rules.

### Bot identity

The markdown comment keeps fallow branding intentionally light. Repository-visible identity such as avatar, bot name, checks, and richer app affordances should come from the GitHub App installation rather than from decorative markdown inside each comment.

For full setup and input reference, see the main repository README and the hosted CI integration docs.
