# CI Integration

Use two gate commands by default: one single-pass full-project gate (bare `fallow` / `npx fallow --ci`, which parses and indexes the codebase once for dead code, architecture, duplication, and health) and one changed-scope gate (`fallow audit`) for pull requests, merge requests, pre-commit hooks, and agent gates. Do not chain `fallow dead-code`, `fallow duplication`, `fallow health`, and `fallow architecture` in sequence in one CI job or `package.json` script.

- **GitHub Actions** supports SARIF, annotations and pull request comments. Leave `command` unset for a single-pass full-project run, or set `command: audit` for a changed-scope PR gate. Set `findings-gate: false` to disable default findings gates. The default is `true`. Set `fail-on-findings: true` to promote warnings. The default is `false`.
- **GitLab CI**. Include `ci/gitlab-ci.yml` and extend `.fallow`. Leave `FALLOW_COMMAND` empty for a single-pass combined run, or set `FALLOW_COMMAND: "audit"` for a changed-scope MR gate. The template supports Code Quality reports, inline annotations, merge request comments and code review comments. Use `--format codeclimate` or `--format gitlab-codequality` for Code Quality reports. If runners cannot reach `raw.githubusercontent.com`, run `fallow setup ci-template gitlab --vendor`. Commit the generated `ci/` files. Use a local include in GitLab. Set `FALLOW_COMMAND` to `health` before you enable scores, trends or snapshots.
- **Any CI**: `npx fallow --ci` (single-pass full gate, equivalent to `--format sarif --fail-on-findings --quiet`) and `npx fallow audit --ci` (changed-scope PR gate).

## Inputs for one command

The Action and the GitLab template exit 2 when you set an input that the command does not use. Remove the input, or select a command that uses it. In GitLab, set the variable to `""` to drop a global value from one job.

| Action input | GitLab variable | Commands |
|--------------|-----------------|----------|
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

## GitLab CI Variables

| Variable | Default | Description |
|----------|---------|-------------|
| `FALLOW_COMMAND` | `""` | Leave this variable empty for a combined run. Set it to `health` for health scores, trends or snapshots. |
| `FALLOW_FINDINGS_GATE` | `true` | Enforce default findings gates. Explicit gates stay active when false. |
| `FALLOW_FAIL_ON_FINDINGS` | `false` | Pass `--fail-on-findings` to promote warnings. |
| `FALLOW_CHANGED_SINCE` | auto | Git ref for incremental analysis. Auto-detected in MR pipelines (`$CI_MERGE_REQUEST_DIFF_BASE_SHA`) |
| `FALLOW_COMMENT` | `false` | Post a summary comment on the MR with findings |
| `FALLOW_REVIEW` | `false` | Post inline code review comments on MR diff lines where findings were found |
| `FALLOW_REVIEW_GUIDANCE` | `false` | Add collapsed "What to do" guidance blocks to inline review comments |
| `FALLOW_SUMMARY_SCOPE` | `all` | Sticky summary scope: `all` keeps project-level findings outside the diff; `diff` applies the diff filter to those findings too |
| `FALLOW_PR_COMMENT_LAYOUT` | `default` | Sticky summary layout: `default`, `compact`, `gate-only`, or `details` |
| `FALLOW_SCORE` | `false` | `FALLOW_COMMAND=health` only. Set to `true` to calculate the health score and grade. |
| `FALLOW_TREND` | `false` | `FALLOW_COMMAND=health` only. Set to `true` to include the score and compare metrics with the latest saved snapshot. |
| `FALLOW_SAVE_SNAPSHOT` | `""` | `FALLOW_COMMAND=health` only. Set to `true` to save a snapshot in `.fallow/snapshots/`, or specify a file path. |
| `FALLOW_ARGS` | - | Additional CLI flags passed through to fallow |
| `GITLAB_TOKEN` | - | Project access token with `api` scope (required for `FALLOW_COMMENT` and `FALLOW_REVIEW`). `CI_JOB_TOKEN` cannot post comments |

**Package manager detection**: The GitLab template auto-detects the project's package manager (npm, pnpm, or yarn) from lockfiles. MR comments and review comments show the correct install/run commands for the detected manager (e.g., `pnpm add -D` vs `npm install --save-dev`).

**Auto `--changed-since` in MR pipelines**: When running in a merge request pipeline, the template automatically sets `--changed-since $CI_MERGE_REQUEST_DIFF_BASE_SHA` unless `FALLOW_CHANGED_SINCE` is explicitly set. This scopes analysis to files changed in the MR without manual configuration.
