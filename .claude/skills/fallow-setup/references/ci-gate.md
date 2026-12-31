# CI gate

Add one gate to the CI provider that the project already uses. Exit code 0 means that the gate passed. Exit code 1 means that the gate found error-severity findings or that the audit result is `fail`. Exit code 2 means invalid input or an execution error. Do not force a successful exit status, because that hides the gate result.

## Select the gate

| Gate | Command | Fails on | Baseline |
|---|---|---|---|
| Changed-code gate | `fallow audit` | Findings that the change introduces in the changed files | Not necessary |
| Whole-project gate | `fallow` | Every error-severity finding in the project | Necessary when the first run has many findings |

Start with the changed-code gate. `fallow audit` uses `--gate new-only` by default, so findings that existed before the change do not fail it. The audit needs the git history of the base ref. In CI, fetch the full history.

## GitHub Actions

```yaml
- uses: actions/checkout@v4
  with:
    fetch-depth: 0
- uses: fallow-rs/fallow@v4
  with:
    command: audit
```

The `version` input of the Action defaults to `^4`. The version in `package.json` does not select the CLI version. To start in report-only mode, add `report-only: true`. Remove it when the team accepts the gate.

## Dependency update bots

Group updates for `fallow`, `fallow-type-aware`, and `fallow-rs/fallow` into one pull request so the npm package, the companion, and the GitHub Action stay on the same major version.

Renovate (`renovate.json`):

```json
{
  "packageRules": [
    {
      "groupName": "fallow",
      "matchPackageNames": ["fallow", "fallow-type-aware", "fallow-rs/fallow"]
    }
  ]
}
```

Dependabot (`.github/dependabot.yml`):

```yaml
version: 2
multi-ecosystem-groups:
  fallow:
    schedule:
      interval: "weekly"
updates:
  - package-ecosystem: "npm"
    directory: "/"
    multi-ecosystem-group: "fallow"
    patterns:
      - "fallow"
      - "fallow-type-aware"
  - package-ecosystem: "github-actions"
    directory: "/"
    multi-ecosystem-group: "fallow"
    patterns:
      - "fallow-rs/fallow"
```

## GitLab CI

```yaml
include:
  - remote: 'https://raw.githubusercontent.com/fallow-rs/fallow/v<version>/ci/gitlab-ci.yml'

fallow:
  extends: .fallow
  variables:
    FALLOW_COMMAND: "audit"
```

Replace `<version>` with the installed Fallow version. When the runners cannot reach `raw.githubusercontent.com`, run `fallow setup ci-template gitlab --vendor` and include the vendored files locally.

## Other CI providers

Run the CLI directly after the dependencies are installed:

```bash
npx fallow audit --base origin/main --format json --quiet
```

Use the runner of the detected package manager, for example `pnpm exec fallow`.

## Baselines

A whole-project gate on an existing project often reports a large backlog on the first run. Save a baseline of that backlog, so that the gate fails only on new findings:

```bash
fallow dead-code --format json --quiet --report-only --save-baseline fallow-baselines/dead-code.json
fallow health --format json --quiet --report-only --save-baseline fallow-baselines/health.json
fallow duplication --format json --quiet --report-only --save-baseline fallow-baselines/duplication.json
```

`--report-only` makes each baseline save exit 0 on an existing backlog. Omit `--report-only` on later `--baseline` runs so CI enforces new findings.

Commit the baseline files. Pass each file to the matching command with `--baseline <path>`. On bare `fallow`, `--baseline` holds the dead-code baseline only: set `baselines.health` and `baselines.duplication` in the config for the other two files. The GitHub Action takes one baseline file as the `baseline` input, and the GitLab template as `FALLOW_BASELINE`. `fallow audit` uses `--dead-code-baseline`, `--health-baseline`, and `--duplication-baseline` instead. `--fail-on-baseline-growth` makes a committed baseline shrink-only. For `fallow audit`, set `audit.failOnBaselineGrowth: true` in the config instead: then CI and the commit gate of `setup agent` use one setting. After a fix, `fallow config baselines prune` removes entries that match no current finding and tightens downgraded health severity buckets, so `--fail-on-stale-baseline` stays green. Point `baselines.deadCode`, `baselines.health` and `baselines.duplication` in the config at the files. Then every command reads its baseline without a flag, and one `fallow config baselines prune` prunes all three. `--no-baseline` turns the config baselines off for one run. Tell the user how many findings the baseline contains, and suggest that the team removes them by category.
