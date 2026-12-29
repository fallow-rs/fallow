# Fallow: Common Workflow Patterns & Recipes

Step-by-step workflows for common fallow usage scenarios.

---

## Table of Contents

- [Full Project Audit](#full-project-audit)
- [PR Quality Gate](#pr-quality-gate)
- [CI Pipeline Setup](#ci-pipeline-setup)
- [Incremental Adoption with Baselines](#incremental-adoption-with-baselines)
- [Monorepo Analysis](#monorepo-analysis)
- [Duplication Threshold CI Gate](#duplication-threshold-ci-gate)
- [Migration from knip](#migration-from-knip)
- [Migration from jscpd](#migration-from-jscpd)
- [Safe Auto-Fix Workflow](#safe-auto-fix-workflow)
- [Production vs Full Audit](#production-vs-full-audit)
- [Debugging False Positives](#debugging-false-positives)
- [Combined Dead Code + Duplication](#combined-dead-code--duplication)
- [Custom Plugin Setup](#custom-plugin-setup)
- [GitHub Code Scanning Integration](#github-code-scanning-integration)
- [Guard `git push` with a Claude Code PreToolUse hook](#guard-git-push-with-a-claude-code-pretooluse-hook)
- [Command Details](#command-details)

---

## Full Project Audit

Complete codebase hygiene audit in one pass (parses and builds the module graph once for dead code, architecture, duplication, and health).

### Step 1: Run single-pass analysis

```bash
fallow --format json --quiet
```

### Step 2: Review finding counts

Read the `dead_code`, `architecture`, `duplication`, and `health` sections in the combined JSON report. Each section holds its `summary` and `findings` array.

### Step 3: Preview auto-fix

```bash
fallow fix --dry-run --format json --quiet > plan.json
```

### Step 4: Apply fixes (after user confirmation)

```bash
fallow fix --plan plan.json --format json --quiet
```

### Step 5: Verify

```bash
fallow --format json --quiet
```

---

## PR Quality Gate

Gate pull requests on findings introduced in changed files (dead code, architecture, complexity, duplication, and styling in one pass).

### Step 1: Audit changed files

```bash
fallow audit --format json --quiet --base main
```

Audit defaults to `--gate new-only`, so inherited findings in touched files stay visible as context without failing the PR. Add `--fail-on-findings` to fail on warn-severity findings too.

### Step 2: Targeted dead-code-only check (optional)

```bash
fallow dead-code --format json --quiet --changed-since main
```

Use `dead-code --changed-since` only when you want dead-code findings alone without base attribution. This command does not distinguish introduced findings from inherited ones.

---

## CI Pipeline Setup

### GitHub Actions: Basic

```yaml
- name: Fallow single-pass gate
  run: npx fallow --fail-on-findings --quiet
```

For pull requests, use `npx fallow audit --base ${{ github.event.pull_request.base.sha }}` to gate changed files in one pass.

### GitHub Actions: With SARIF Upload

```yaml
- name: Fallow analysis
  run: npx fallow --ci > fallow.sarif
  continue-on-error: true  # --ci sets --fail-on-findings; continue to upload SARIF even if findings found

- name: Upload SARIF
  uses: github/codeql-action/upload-sarif@v3
  with:
    sarif_file: fallow.sarif
```

### GitHub Actions: Using the Official Action

```yaml
- uses: fallow-rs/fallow@v4
  with:
    findings-gate: true
```

Omitting `command` runs the single-pass combined gate. Set `command: audit` on pull-request workflows to gate only introduced findings in changed files.

### GitHub Actions: Security Delta Gate

Fail a PR only when it introduces new security candidates (or makes existing ones newly reachable). Gated failures exit with code 8; the `findings` output counts only matching gate candidates. Set `comment: true` for a sticky PR comment (marker `fallow-security`). Review comments and check runs skip security.

```yaml
- uses: fallow-rs/fallow@v4
  with:
    command: security
    security-gate: new   # or newly-reachable (needs a base ref via changed-since or PR auto-scoping)
    args: --candidates   # without it, the gate exits 2 when the defaults hide all matching candidates
```

GitLab equivalent: `FALLOW_COMMAND: "security"` with `FALLOW_SECURITY_GATE: "new"` and `FALLOW_ARGS: "--candidates"`.

### GitHub Actions: With Health Score

```yaml
- uses: fallow-rs/fallow@v4
  with:
    command: health
    score: true
    changed-since: main
```

Computes a health score (0-100 with letter grade) and enables the health delta header in PR comments. `score`, `trend` and `save-snapshot` need `command: health`. The Action exits 2 when an input is set that the command does not use.

### GitHub Actions: Severity-Aware PR Quality Gate (Audit)

```yaml
- uses: fallow-rs/fallow@v4
  with:
    command: audit
    gate: new-only        # default; fails only on findings introduced by this PR
    findings-gate: true
```

Runs `fallow audit` to combine dead-code + complexity + duplication scoped to changed files. The gate respects rule severity from `.fallowrc.json`, so `unused-export: warn` projects do not fail when a PR touches a file with pre-existing warn-tier findings. Use `gate: all` to fail also on the error-severity findings in changed files that the PR did not introduce. Under both gates, a warning fails the job only with `fail-on-findings: true`.

The action exposes `outputs.verdict` (`pass`/`warn`/`fail`) and `outputs.gate` for downstream conditionals; `outputs.findings` holds the total count under both gates, with inherited findings and warnings. With `gate: new-only`, the `attribution` object in the JSON report gives the introduced and the inherited counts when fallow compared the run with the base. With `gate: all`, fallow does not make this comparison, and these counts are 0.

```yaml
- uses: fallow-rs/fallow@v4
  id: fallow
  with:
    command: audit

- name: Block release on regression
  if: steps.fallow.outputs.verdict == 'fail'
  run: exit 1
```

Three additional outputs surface silent failures in the action's PR comment / review steps. `outputs.changed-files-unavailable` (`true`/`false`, default `false`) signals that the analyze step could not enumerate PR-changed files (transient GitHub API failure, expired token, missing permissions), so analysis ran against the full codebase. `outputs.post-skipped-reason` (`none`/`pagination_failure`) signals the Post review comments step aborted to avoid duplicate threads. `outputs.dedup-lookup-failed` (`true`/`false`) signals that fallow could not read the existing comments on the Post PR comment or Post review comments step, so that step posted nothing. `post-skipped-reason` is empty when the review step does not run. Gate on these to detect degraded posting state and re-run the action.

### GitHub Actions: Inline PR Annotations (No Advanced Security)

The official action supports inline PR annotations via GitHub workflow commands. This does not require Advanced Security (unlike SARIF upload) and works on any GitHub plan.

```yaml
- uses: fallow-rs/fallow@v4
  with:
    changed-since: main
    annotations: true
    max-annotations: 50   # default: 50, limits annotation count
```

Annotations appear as inline warnings on the PR diff. They work with all commands (`dead-code`, `duplication`, `health`, and the default combined mode). The `max-annotations` input prevents annotation flooding on large projects.

### GitHub Actions: PR-Scoped Check

```yaml
- name: Audit changed files
  run: npx fallow audit --format json --quiet --base ${{ github.event.pull_request.base.sha }}
```

### GitHub Actions: Duplication Gate

```yaml
- name: Duplication check
  run: npx fallow duplication --format json --quiet --threshold 5 --mode exact
```

Fails if overall duplication exceeds 5%.

### GitHub Actions: PR-Scoped Duplication Check

```yaml
- name: Check duplication in changed files
  run: npx fallow duplication --format json --quiet --changed-since ${{ github.event.pull_request.base.sha }}
```

Only reports duplication in files modified by the PR.

### GitLab CI: Using the Official Template

```yaml
include:
  - remote: 'https://raw.githubusercontent.com/fallow-rs/fallow/main/ci/gitlab-ci.yml'

fallow:
  extends: .fallow
  variables:
    FALLOW_FINDINGS_GATE: "true"
```

Leaving `FALLOW_COMMAND` empty runs the single-pass combined gate (set `FALLOW_COMMAND: "audit"` for a changed-scope MR gate). Generates Code Quality reports (inline MR annotations) automatically. In MR pipelines, `--changed-since` is automatically set to the merge base (`$CI_MERGE_REQUEST_DIFF_BASE_SHA`); no manual configuration needed.

If runners cannot reach `raw.githubusercontent.com`, run `fallow setup ci-template gitlab --vendor`, commit the generated `ci/` files, and use GitLab's local include syntax:

```yaml
include:
  - local: 'ci/gitlab-ci.yml'
```

### GitLab CI: With MR Summary Comments

```yaml
include:
  - remote: 'https://raw.githubusercontent.com/fallow-rs/fallow/main/ci/gitlab-ci.yml'

fallow:
  extends: .fallow
  variables:
    FALLOW_COMMENT: "true"
    FALLOW_SUMMARY_SCOPE: "diff"
    FALLOW_PR_COMMENT_LAYOUT: "gate-only"
```

Posts a summary comment on the MR with finding counts and findings. In MR pipelines, `--changed-since` is auto-detected from `$CI_MERGE_REQUEST_DIFF_BASE_SHA`, so only findings from changed files are reported. `FALLOW_SUMMARY_SCOPE: "diff"` also hides project-level dependency/catalog/override findings whose anchor line is outside the diff. `FALLOW_PR_COMMENT_LAYOUT: "gate-only"` keeps the sticky comment compact when GitLab Code Quality is the primary review surface. Requires `GITLAB_TOKEN` CI/CD variable (project access token with `api` scope); `CI_JOB_TOKEN` is read-only for MR notes in the official GitLab API.

### GitLab CI: With Inline Code Review Comments

```yaml
include:
  - remote: 'https://raw.githubusercontent.com/fallow-rs/fallow/main/ci/gitlab-ci.yml'

fallow:
  extends: .fallow
  variables:
    FALLOW_REVIEW: "true"
    FALLOW_REVIEW_GUIDANCE: "true"
```

Posts inline review comments directly on the MR diff lines where issues were found. `FALLOW_REVIEW_GUIDANCE: "true"` adds collapsed "What to do" guidance blocks to each inline finding. This gives developers precise feedback without leaving the code review flow. Can be combined with `FALLOW_COMMENT: "true"` for both a summary and inline comments. Requires `GITLAB_TOKEN`.

### GitLab CI: Combined MR Comments + Review

```yaml
include:
  - remote: 'https://raw.githubusercontent.com/fallow-rs/fallow/main/ci/gitlab-ci.yml'

fallow:
  extends: .fallow
  variables:
    FALLOW_COMMENT: "true"
    FALLOW_SUMMARY_SCOPE: "diff"
    FALLOW_PR_COMMENT_LAYOUT: "gate-only"
    FALLOW_REVIEW: "true"
    FALLOW_REVIEW_GUIDANCE: "true"
    FALLOW_FINDINGS_GATE: "true"
```

Posts both a summary comment and inline review comments on the MR. `FALLOW_SUMMARY_SCOPE: "diff"` and `FALLOW_PR_COMMENT_LAYOUT` only affect the sticky summary; inline review comments remain anchored to diff lines. The template auto-detects the package manager (npm/pnpm/yarn) from lockfiles, so review comments show the correct commands for the project (e.g., `pnpm remove` instead of `npm uninstall`).

### GitLab CI: With Health Score and Trend

```yaml
include:
  - remote: 'https://raw.githubusercontent.com/fallow-rs/fallow/main/ci/gitlab-ci.yml'

fallow:
  extends: .fallow
  variables:
    FALLOW_COMMAND: "health"
    FALLOW_SCORE: "true"
    FALLOW_TREND: "true"
    FALLOW_COMMENT: "true"
```

Computes the health score and compares against saved snapshots. The MR comment includes a health delta header showing score changes. `FALLOW_TREND` implies `FALLOW_SCORE`.

### GitLab CI: Manual (Without Template)

```yaml
fallow:
  image: node:22-slim
  script:
    - npx fallow --fail-on-findings --quiet --format json > fallow-results.json
  artifacts:
    paths:
      - fallow-results.json
```

---

## Incremental Adoption with Baselines

For large projects with existing dead code. Adopt gradually without fixing everything at once.

### Step 1: Save current state as baseline

```bash
fallow dead-code --format json --quiet --report-only --save-baseline fallow-baselines/dead-code.json
```

`--report-only` exits 0 when the repository already has error-severity findings. Omit it on later `--baseline` runs so CI enforces new findings.

### Step 2: Commit the baseline

```bash
git add fallow-baselines/dead-code.json
git commit -m "chore: add fallow baseline"
```

### Step 3: CI only fails on NEW findings

```bash
fallow dead-code --format json --quiet --baseline fallow-baselines/dead-code.json --fail-on-findings
```

### Step 4: Gradually fix and prune the baseline

As you fix existing findings or lower the severity of baselined health findings, update the baseline with prune. Prune removes entries that match no current finding, tightens downgraded health severity buckets, and never adds an entry, so a new finding stays visible:

```bash
fallow config baselines prune --only-analyses dead-code --dead-code-baseline fallow-baselines/dead-code.json --format json --quiet
```

With `baselines.deadCode`, `baselines.health` and `baselines.duplication` in the config, every command reads its baseline without a flag, and `fallow config baselines prune` prunes all three files in one run. Pass `--only-analyses <dead-code|health|duplication>` to select specific baseline kinds when other configured baselines use a different mode. Pass `--production` or `--include-entry-exports` when the file was saved with that flag, or the prune refuses the file. Use `--save-baseline` only to record new findings on purpose. `fallow setup hooks install --target git --prune-baselines` runs the prune in the pre-commit hook and stages the pruned files.

### Duplication baseline

Same pattern works for duplication:

```bash
fallow duplication --format json --quiet --report-only --save-baseline fallow-baselines/duplication.json --threshold 5
fallow duplication --format json --quiet --baseline fallow-baselines/duplication.json --threshold 5
```

---

## Monorepo Analysis

### Analyze the full monorepo

```bash
fallow dead-code --format json --quiet
```

Fallow auto-detects workspaces from `package.json` workspaces or `pnpm-workspace.yaml`.

### Analyze a single package

```bash
fallow dead-code --format json --quiet --workspace my-package
```

Full cross-workspace graph is built (so imports between packages are resolved), but only findings in `my-package` are reported.

### Per-package CI

Run analysis for each workspace package separately:

```bash
fallow dead-code --format json --quiet --workspace package-a --fail-on-findings
fallow dead-code --format json --quiet --workspace package-b --fail-on-findings
```

### List all discovered files across workspaces

```bash
fallow project info --files --format json --quiet
```

---

## Duplication Threshold CI Gate

Enforce a maximum duplication percentage.

### Step 1: Measure current duplication

```bash
fallow duplication --format json --quiet
```

Check `duplication_percentage` in the JSON output.

### Step 2: Set threshold slightly above current

If current duplication is 3.8%, set threshold to 5%:

```bash
fallow duplication --format json --quiet --threshold 5
```

Exits with code 1 if duplication exceeds 5%.

### Step 3: Tighten over time

As you reduce duplication, lower the threshold.

### Cross-directory only

To ignore duplication within the same directory (local helpers, similar test files):

```bash
fallow duplication --format json --quiet --threshold 5 --skip-local
```

---

## Migration from knip

### Step 1: Preview migration

```bash
fallow migrate --dry-run
```

Shows what config would be generated. Auto-detects `knip.json`, `.knip.json`, `knip.jsonc`, `.knip.jsonc`, or `package.json#knip`.

### Step 2: Apply migration

```bash
fallow migrate
```

Creates `.fallowrc.json` with mapped settings:
- Knip `rules`, `exclude` and `include` set fallow `rules`. An `include` list with only `nsExports`, `nsTypes` or `classMembers` keeps the default checks.
- knip `ignore` → fallow `ignoreFindings` (matching dead-code findings are
  hidden, but matching files remain in the module graph; leading `!` exceptions
  are preserved; multi-source findings stay visible unless every source owner
  matches)
- knip `ignoreDependencies` → fallow `ignoreDependencies` (a regex such as `@org/.+` becomes the glob `@org/*` when the glob matches the same packages; other regexes are skipped with a warning)
- Fallow keeps the boolean form of `ignoreExportsUsedInFile` and the `type` and `interface` keys. Both keys control the same type check. If `class`, `enum`, `function` and `variable` are all true, fallow sets `unusedExports` to true. It warns about a subset of those kinds or an enabled `member`.
- Knip `ignoreUnresolved` becomes `ignoreUnresolvedImports`. Fallow escapes literal glob characters. It writes a leading `./` as `[.]/` so the pattern stays relative. It warns about regular expressions it cannot translate. Workspace entries apply to all workspaces.
- Knip `cycles.allow` becomes `circularDependencies.allow`. If you configure or include `cycles`, fallow skips lazy imports unless `cycles.dynamicImports` is true. It can still report cycles through a top-level `await import()`.
- Unmappable fields generate warnings with suggestions

### Step 3: Compare results

```bash
# Run fallow
fallow dead-code --format json --quiet

# Compare with knip output
npx knip --reporter json
```

### Step 4: Remove knip config

Once satisfied, remove the old `knip.json` and uninstall knip.

---

## Migration from jscpd

### Step 1: Preview migration

```bash
fallow migrate --dry-run
```

Auto-detects `.jscpd.json` or `package.json#jscpd`.

### Step 2: Apply migration

```bash
fallow migrate
```

Maps jscpd settings:
- `minTokens` → `duplication.minTokens`
- `minLines` → `duplication.minLines`
- `threshold` → `duplication.threshold`, with `duplication.tests.ignore: false` because jscpd counts test files
- `mode` → `duplication.mode`

### Step 3: Compare results

```bash
fallow duplication --format json --quiet
```

### Detection mode mapping

| jscpd | fallow |
|-------|--------|
| Default (exact tokens) | `exact` (default) |
| n/a | `structural` (local renames) |
| n/a | `loose` (all names and literals) |

---

## Safe Auto-Fix Workflow

### Step 1: Dry-run first

```bash
fallow fix --dry-run --format json --quiet > plan.json
```

### Step 2: Review each proposed change

Review the `fixes` array and the exact edits in `plan.files`. Check the target paths and each replacement. Keep the saved preview private.

### Step 3: Confirm with user before applying

Show the proposed changes. Wait for user confirmation.

### Step 4: Apply

```bash
fallow fix --plan plan.json --format json --quiet
```

### Step 5: Verify

```bash
fallow dead-code --format json --quiet
```

### Step 6: Run project tests

After auto-fix, always run the project's test suite to verify nothing broke.

---

## Production vs Full Audit

### Full audit (default)

```bash
fallow dead-code --format json --quiet
```

Includes all files, all scripts, all dependencies (including devDependencies).

### Production audit

```bash
fallow dead-code --format json --quiet --production
```

Differences:
- Excludes: `*.test.*`, `*.spec.*`, `*.stories.*`, `__tests__/**`, `__mocks__/**`
- Only analyzes: `start`, `build`, `serve`, `preview`, `prepare` scripts
- Skips: unused devDependency detection
- Adds: type-only production dependency detection

Use production mode for:
- Checking what ships to users
- Finding dependencies that should be devDependencies
- CI pipelines focused on production bundle

Use full mode for:
- Complete codebase hygiene
- Finding unused test utilities
- Auditing devDependency usage

---

## Debugging False Positives

### Trace an export's usage chain

```bash
fallow dead-code --format json --quiet --trace src/utils.ts:myFunction
```

Shows where `myFunction` is imported (or not imported) and why it's flagged.

### Trace all edges for a file

```bash
fallow dead-code --format json --quiet --trace-file src/utils.ts
```

Shows all imports/exports for the file and their resolution status.

### Trace a dependency

```bash
fallow dead-code --format json --quiet --trace-dependency lodash
```

Shows all files that import lodash.

### If the trace shows it IS used

The export might be consumed through a pattern fallow can't resolve (fully dynamic import, reflection). Add a suppression:

```typescript
// fallow-ignore-next-line unused-export
export const dynamicallyUsed = createHandler();
```

### If the trace shows it's NOT used

The trace found no static use. Check dynamic imports, reflection, and external callers before removal. If the export must remain, mark it as intentionally kept:

```typescript
// fallow-ignore-next-line unused-export
export const publicApi = createWidget();  // Used by external consumers
```

---

## Combined Dead Code + Duplication

Cross-reference dead code with duplication findings to find high-priority cleanup targets.

### Step 1: Run combined analysis

```bash
fallow dead-code --format json --quiet --include-duplication
```

This adds duplication context to dead code findings, identifying clone instances that exist in unused files or overlap with unused exports.

### Step 2: Prioritize cleanup

Focus on findings that are BOTH dead code and duplicated:
- Unused files containing duplicate code → delete the file entirely
- Unused exports that are clones of other exports → remove the duplicate

---

## Custom Plugin Setup

For frameworks not covered by the current built-in registry in the `plugins` field of `fallow schema`.

### Option 1: Inline framework config

```jsonc
// .fallowrc.json
{
  "framework": [
    {
      "name": "my-framework",
      "enablers": ["my-framework"],
      "entryPoints": ["src/routes/**/*.ts", "src/middleware/**/*.ts"]
    }
  ]
}
```

### Option 2: External plugin file

Create `.fallow/plugins/my-framework.jsonc`:

```jsonc
{
  "name": "my-framework",
  "detection": { "type": "dependency", "package": "my-framework" },
  "entryPoints": ["src/routes/**/*.ts"],
  "alwaysUsed": ["src/bootstrap.ts"],
  "usedExports": [{ "pattern": "src/config.ts", "exports": ["default"] }],
  "toolingDependencies": ["my-framework-cli"]
}
```

### Option 3: Plugin directory

```jsonc
// .fallowrc.json
{
  "plugins": ["tools/plugins/"]
}
```

Place `.jsonc`, `.json`, or `.toml` plugin files in that directory.

---

## GitHub Code Scanning Integration

Upload fallow results to GitHub's Code Scanning dashboard.

### Step 1: Generate SARIF output

```bash
fallow --format sarif --quiet > fallow.sarif
```

### Step 2: Upload via GitHub Action

```yaml
- name: Upload SARIF
  uses: github/codeql-action/upload-sarif@v3
  with:
    sarif_file: fallow.sarif
```

### All-in-one with `--ci`

```bash
fallow --ci > fallow.sarif
```

The `--ci` flag is equivalent to `--format sarif --fail-on-findings --quiet`. Exit code 1 means findings exist. Capture that status, let the SARIF upload step run, then reapply the captured status in a final gate step. Do not discard every outcome, because validation and execution failures need to remain distinguishable from findings.

---

## Guard `git push` with a Claude Code PreToolUse hook

Use this when Claude Code is allowed to run Git commands in a repository that already uses fallow.

The pattern is a local agent gate, not a Git hook. Claude Code intercepts its own `Bash` tool calls before execution. When Claude tries `git commit` or `git push`, the hook runs:

```bash
fallow audit --format json --quiet --explain --gate-marker agent
```

For a plain `git commit`, the hook adds `--staged` when the index differs from the work tree, because Git commits the index.

Behavior:

- `pass`: allow the command
- `warn`: allow the command
- `fail`: exit 2 and write the raw audit JSON to stderr
- runtime error JSON like `{ "error": true, ... }`: fail open, do not block

Because Claude receives stderr as tool feedback on a blocked `PreToolUse` call, it can read the structured findings (including `_meta.docs` links and `actions`), fix the code, and retry the Git command.

Install it automatically:

```bash
fallow setup hooks install --target agent
```

Remove it later with:

```bash
fallow setup hooks uninstall --target agent
```

Manual files:

### `.claude/settings.json`

This is the handler that the install writes for a project. When your file holds another handler, run the install again. The matcher names the two Claude Code tools that run a shell command. The install replaces the fallow handler in each matcher group with one handler. It keeps a wider matcher on the fallow group (for example `Bash|Monitor|PowerShell`), and it does not change your own handlers or their matcher.

```json
{
  "$schema": "https://json.schemastore.org/claude-code-settings.json",
  "hooks": {
    "PreToolUse": [
      {
        "matcher": "Bash|Monitor",
        "hooks": [
          {
            "type": "command",
            "command": "r=\"$(cd -P \"$CLAUDE_PROJECT_DIR\" 2>/dev/null && pwd -P)\" || exit 0; d=\"$(pwd -P)\"; until [ \"$d\" = \"$r\" ] || [ -e \"$d/.git\" ] || [ \"$d\" = / ]; do d=\"$(dirname \"$d\")\"; done; if [ \"$d\" = \"$r\" ]; then cd -P \"$r\"; fi; exec \"$r/.claude/hooks/fallow-gate.sh\""
          }
        ]
      }
    ]
  }
}
```

### `.claude/hooks/fallow-gate.sh`

Prefer `fallow setup hooks install --target agent` to install this file. The script is written and maintained by fallow itself; the canonical source is [`crates/cli/src/setup_hooks/fallow-gate.sh`](https://github.com/fallow-rs/fallow/blob/main/crates/cli/src/setup_hooks/fallow-gate.sh).

Behavior you can rely on:
- The handler runs only the script under `$CLAUDE_PROJECT_DIR`, never a `.claude/hooks/fallow-gate.sh` that a nested repository, submodule or package supplies. It walks up from the session directory and checks for a `.git` entry before it reaches `$CLAUDE_PROJECT_DIR`. When it reaches that directory, it runs the script there, so a session in a package directory audits the install root. When a nested worktree or repository comes first, it runs the same script from the session directory.
- The hook process can start in a directory that is not the session directory, for example in the main checkout when the session works in a nested git worktree. The script reads the session directory from the `cwd` field of the hook input and finds the audit root from it with the same walk. The walk accepts only a `fallow-gate.sh` with the marker line of a generated script. When the walk finds no script, for example with the user-scope script in `$HOME`, the audit root is the directory of the hook process when it is in the git work tree of the session. Else it is the git top level of the session directory, or the session directory outside a git repository. The audit root is never `$HOME`. The script compares physical paths, so a symlink does not change the walk. When the hook input has no usable `cwd`, the audit runs in the directory of the hook process.
- A `git commit` or `git push` can name another work tree. The script audits only that target when the command has the strict form `[cd <dir> &&] git [-C <dir>]... commit|push [<option or name>]...` and git reports another work tree for the target (`git rev-parse --show-toplevel --absolute-git-dir` gives a different top level and a different git directory than for the session directory). For a push, the common git directory must differ too: linked worktrees share refs, so a push from another linked worktree of the session repository audits the session tree and the target. The one exception is a push that cannot send the session branch: the options are only `-u`, `-q`, `--set-upstream`, `--force-with-lease` and `--force-if-includes`, `git rev-parse --symbolic-full-name` gives the checked-out branch of the target for each refspec source, that branch is not the session branch, and a push without a refspec has `push.default` unset or `simple`, `current`, `upstream` or `nothing` and no remote `push` or `mirror` setting. That push audits only the target. A git error during this check keeps the session audit. A target in the same work tree keeps the session audit, because `git commit` commits the whole index. Each word in the strict form must be inert: a `-C` directory resolves physically as in git, a `cd` directory starts with `/`, `./` or `../`, a double-quoted word holds no `$`, backquote or backslash, and only a short list of options such as `-m`, `--amend`, `-S` and `-u` is allowed. Any other command audits the session tree as before, plus each directory that it names in another work tree. The gate blocks when one audit fails.
- Runs only when the intercepted command is a `git commit`, `git push` or `git subtree push`, including invocations that pass git-level options before the subcommand (`git -c user.name=x commit`, `git --no-pager commit`, `git -C dir push`, `git --git-dir=/x push`); anything else exits 0. Set `FALLOW_GATE_DEBUG=1` to log skipped commands to stderr.
- Finds a git write in nested commands too. It reads the command that git runs (`git submodule foreach`, `git rebase --exec`, `git bisect run`, `git filter-branch`), the text that `eval` or a shell runs, and a here-document that a program of the same command runs. That program is a shell, `ssh`, `su`, Python, Node.js, Deno, Bun, Perl, Ruby, PHP or `make`. It reads the here-document from the standard input, or it runs the file that the command wrote from it. When the program has its code in an option or in another file (`python3 -c`, `node post.mjs`), the here-document is data. In a program that is not a shell, the gate looks for `git` with `commit` or `push` at the start of a string, a list item or a line.
- Reads `tool_input.command` and decides if the command is a git write before it starts any program. Most hook inputs need no helper. A hook input that the small built-in reader cannot decode uses the reader order below.
- Runs only a fallow that the install trusts, never a launcher of the audited tree or its parents. A project-scope gate tries the `node_modules/.bin/fallow` of its install root (two directories above the script), then Yarn Plug'n'Play (`yarn bin fallow` and `yarn exec fallow --`) when a `.pnp.cjs`, `.pnp.js`, or `.pnp.mjs` manifest exists at or above the install root up to the git root, then the `fallow` on PATH, then non-PnP `yarn` and `npx --no-install fallow` in the install root. With `--local-only` (or `FALLOW_GATE_LOCAL_ONLY=1`), a project-scope gate never falls back to `PATH`, non-PnP `yarn`, or `npx --no-install` (for input reading, report reading, or auditing; `jq` stays allowed as a JSON reader) and blocks with exit 2 and an install hint when the project's fallow is missing or fails the `--version` probe. Set `FALLOW_GATE_LOCAL_ONLY=0` to allow `PATH` fallback for one session. A user-scope gate (`--user`) tries the absolute fallow path that the install recorded, then the `fallow` on PATH. The install records the first `fallow` on PATH, as found, that is outside the project, has no `node_modules` component and is not a version-manager shim. Else it records the running binary under the same rule.
- Skips a recorded fallow or a fallow on PATH that is a version-manager shim. A shim is a file in a directory named `shims` (in any letter case), in `.volta/bin` or `volta/bin`, or in the `bin` directory of `VOLTA_HOME`. A link chain with a hop in such a directory, or with a last file named `mise`, `asdf` or `volta-shim`, is a shim too.
- Removes PATH entries before it runs the first program: each empty or relative entry, each entry with a `node_modules` component in any letter case, and each entry below the tree of the process directory or of the install root. After it reads the session directory, it also removes each entry below the session tree and below the git top level of the session. Before git runs in a target of the git write, it removes the entries below the tree of each target. A target tree that is exactly `$HOME` removes only `$HOME` itself. So `git`, `jq` and the other helpers resolve only through the remaining entries.
- Blocks the command when the target trees remove a program that the gate found without them: the git, the fallow on PATH (when no recorded fallow exists), or the jq that reads the audit report (when no fallow reader exists). The block message names the target.
- Reads the hook input with a shell reader that decodes every JSON string escape. A hook input over 8192 characters (1024 characters under bash below version 4), or one that the shell reader cannot decode, needs another reader by its absolute path: the fallow that the install recorded (or the launcher of the install root), then jq, then the fallow on PATH. Yarn and `npx` never read the hook input. Before that reader runs, the gate removes from PATH the tree of each `cwd` value of the hook input. When the reader lies in the session tree, the gate blocks the command. When no such reader exists, the gate blocks a command that can be a git commit or push and allows any other command.
- Resolves each `cd` physically (`cd -P`), and the handlers run the script at the resolved path. The JSON reader for the audit report uses the same order as the audit runner. Every `git` call of the gate passes `-c safe.bareRepository=explicit`, so a directory with the shape of a bare repository cannot name another work tree. A missing JSON reader or audit runner causes a stderr skip notice, or a block under `FALLOW_GATE_STRICT=1`. Check `fallow setup agent status --format json --quiet` after setup for missing or unverified runtimes. Approve project trust and the hook in the harness before you rely on the gate.
- Enforces a version floor via `FALLOW_GATE_MIN_VERSION`. The installed gate script holds the default floor (currently `2.85.0`). Fallow maintainers raise that default by hand; `fallow setup hooks install` does not set it to the installed version. Binaries below the floor are blocked with an upgrade hint. Set the env var to the empty string to disable the check.
- Runs `fallow audit --format json --quiet --explain --gate-marker agent`. On verdict=`fail`, it writes a short block message to stderr: the line `fallow-gate: blocked by fallow <version> at <binary>`, the verdict, one line for each finding that caused the block (`<kind> <path>:<line> <name>`, at most 50 lines), and the path of the full JSON report. Under the default `gate = "new-only"` the listed findings are the ones with `introduced: true`; under `gate = "all"` they are all findings that are not warnings. The full report goes to `.fallow/gate-report.json` in the audited tree, or to `FALLOW_GATE_REPORT` when set (a relative path resolves against the audited tree). The gate does not write the report through a link in the audited tree, also for an absolute `FALLOW_GATE_REPORT`; it names a temporary copy instead. Set `FALLOW_GATE_OUTPUT=json` to write the full JSON envelope to stderr instead, preceded by `fallow-gate: blocked by fallow <version> at <binary>` so the responsible binary is always identifiable. The gate marker lets local Impact record blocked-then-cleared agent gate events when Impact is enabled.
- Audits the content that the Git command takes. A plain `git commit` records the index. When the index differs from the work tree in a tracked file, the gate runs the audit with `--staged`, which compares the index with `HEAD`. The block message then says that the audit read the staged content: run `git add` for each corrected file before the next commit. `git commit -a`, `--all`, a pathspec, and a `git add` before the commit in the same command take content from the work tree, so the gate audits the work tree. The gate audits the work tree and the index when the command also pushes, changes the index at another place (for example `until git commit; do git add -A; done`), or runs a program that the gate does not know (for example `npm test && git commit`). `--staged` needs fallow 3.43.0 or later. With an older version, the gate prints a notice and audits the work tree.
- A `fail` verdict blocks the command regardless of the exit code of `fallow audit`. A `warn` verdict allows the command.
- Fails open by default when it cannot run the audit of a git commit or push. Each such notice has a second line that names `FALLOW_GATE_STRICT=1`. Set `FALLOW_GATE_STRICT=1` to block instead (exit 2). To turn on strict mode for each user of a repository, run `fallow setup agent install --strict` and commit the gate script. A reinstall keeps that value until `--no-strict`. A non-empty `FALLOW_GATE_STRICT` overrides the value of the script, so `FALLOW_GATE_STRICT=0` skips the audit for one session. Strict mode covers these cases after the gate knows that the command is a git commit or push: no fallow binary, no JSON reader and no jq, an audit report that the gate cannot read, an audit runtime error, an unexpected non-zero audit exit, and a working directory that no longer exists. The block message names the fix, for example the install step of the project dependencies. A fresh clone without an install blocks in strict mode. In a repository with no commit, the audit finds no base branch, so strict mode blocks the first commit. Strict mode also blocks a hook input that the gate cannot read, or that has no command in the expected field, when the text of the input can hold a git commit or push. The default mode prints `fallow-gate: invalid tool input, skipping audit.` for such an input. An input with a `tool_name` other than `Bash` passes when it has no command.

### Limits of the gate

The gate reads the text of one shell command before the command runs. It helps an agent to find problems early. It is not a security boundary. The gate does not audit these cases:

- A script or a program that runs Git, for example `./release.sh`, `make publish`, `npm version` or `gh pr create`. This includes a script that the same command writes without a here-document, for example `echo 'git push' > s.sh && sh s.sh`.
- A Git alias, for example `git ci`.
- A Git command that makes or sends commits with another subcommand, for example `git merge`, `git cherry-pick`, `git revert`, `git am` or `git commit-tree`.
- A command that the agent starts with a tool other than `Bash` or, in Claude Code, `Monitor`. The gate does not read the syntax of `PowerShell` commands.

More limits apply to a command that the gate audits:

- For `git push`, the gate audits the work tree, not the commits that the push sends. A correction that is not committed can thus hide a finding in a pushed commit.
- For `git add b.txt && git commit`, the gate audits the work tree. A finding in the staged content of another file stays hidden when its work tree copy is already correct.
- An untracked file is part of the audited work tree. When a staged file imports an untracked file and no tracked file differs from the index, the audit does not report the missing file.

Use two more checks that these limits do not affect. The Git pre-commit hook (`fallow setup hooks install --target git`) audits the index for a `git commit` from a script or an alias too. It skips the first commit of a repository, because no `HEAD` exists. `fallow audit` as a required CI check audits the pushed commits.

### `.codex/hooks.json`

Codex reads the same PreToolUse shape and runs the same gate script from `.codex/hooks/fallow-gate.sh`. Codex runs hook commands from the session directory and sets no project directory variable. The handler finds the install root at run time: the git top level of the session directory, from `git rev-parse --show-cdup` (git runs with `safe.bareRepository=explicit`) plus the path of the install root below it, which `fallow setup agent install` writes. Outside a git work tree the top level is the session directory. The handler runs only the script of that root, from that root, so each clone and linked worktree keeps the gate. It exits 0 without a gate when the top level is inside the work tree of another repository (a nested repository; a work tree at `$HOME` does not count), or when the walk from the session directory finds a `.git` entry before the install root. A linked worktree that the outer repository lists in `git worktree list` is its own checkout and keeps the gate. A submodule or another repository nested in a work tree gets no Codex gate: install the gate in the outer repository. `fallow setup agent install` and `fallow setup agent status` print a warning for such an install root. `fallow setup agent status` reports a fallow handler that differs from this form as `stale`:

```json
{
  "hooks": {
    "PreToolUse": [
      {
        "matcher": "^Bash$",
        "hooks": [
          {
            "type": "command",
            "command": "<the handler command that fallow setup agent install writes>"
          }
        ]
      }
    ]
  }
}
```

Codex loads project hooks only when the project `.codex/` layer is trusted, and it asks you to review each new or changed hook in `/hooks` before it runs.

Excerpt of the `AGENTS.md` routing block (written for Codex, also read by other agents; the template is `crates/cli/src/setup_hooks/agents_block.md`). The block follows the installed gate. With `--strict`, or a strict gate script from an earlier install, it says that a runtime error blocks the commit or push. Otherwise it says that a runtime error does not block. The `audit.gate` hint uses the syntax of the fallow config file of the project:

```md
Fallow checks the changed code before each `git commit` and `git push`. `fallow setup agent install` adds a `PreToolUse` hook for Claude Code and Codex and a `beforeShellExecution` hook for Grok Build (formerly Cursor). Each hook blocks the command when the verdict is `fail`. When no hook runs the gate, run `fallow audit --format json --quiet --explain --gate-marker agent` before each commit and push.
```

Keep `fallow audit` in CI alongside this local gate. The hooks cover Claude Code, Codex, and Grok Build. Human pushes can still bypass them.

### `.cursor/hooks.json`

Run `fallow setup hooks install --target agent --agent grok` for Grok Build. The project hook runs `.cursor/hooks/fallow-gate.sh` from the workspace. With `--user`, the hook runs `./hooks/fallow-gate.sh` from `~/.cursor`. Both read `command` and `cwd` from the event. The hook returns `allow` for commands other than Git commits and pushes.

The three agent hooks use the same audit rules. A valid `fail` verdict blocks the command even if the audit exits with code 2. Grok Build receives `deny` with the verdict, findings and report path in `agent_message`. Grok Build always receives this short message, even with `FALLOW_GATE_OUTPUT=json`. Other verdicts allow the command. If the audit cannot give a verdict, the hook prints a diagnostic and allows the command by default. This includes a missing binary, an error report, a timeout or unreadable output. Install with `--strict` or set `FALLOW_GATE_STRICT=1` to block the command in these cases.

### Remove the hook

```bash
fallow setup hooks uninstall --target agent
```

Removes the fallow-gate handler from each matcher group of `.claude/settings.json`, `.cursor/hooks.json`, and `.codex/hooks.json` (preserving any other handlers, and deleting `.codex/hooks.json` or `.cursor/hooks.json` when no other settings remain), deletes each `fallow-gate.sh` that still carries the `# Generated by fallow setup-hooks.` marker, and strips the managed block from `AGENTS.md`. Idempotent: a second run reports `unchanged` / `not present` and exits 0. When a settings file is not valid JSON and can hold the fallow handler, the uninstall stops and keeps the script, so no handler points to a missing file. Correct the file, then run the uninstall again.

Use `--force` to remove a hook script that the user has edited (the marker is no longer present). Use `--dry-run` to preview without touching files.

### Distinguish from `fallow setup hooks install --target git`

`fallow setup hooks install --target git` is a different target: it scaffolds a shell-level Git pre-commit hook under `.git/hooks/` that runs `fallow` on changed files. That is the *human* enforcement path. `fallow setup hooks install --target agent` is the *agent* enforcement path, targeting `.claude/`, `.codex/`, `.cursor/`, and `AGENTS.md`. Both can live in the same repo: git hooks catch human commits, the agent gate catches agent commits.

---

## Command Details

Detail for the short workflows in `SKILL.md`.

### Constant parameters

```bash
fallow dead-code --only-rules constant-parameter --production --format json --quiet
```

The opt-in rule reports a parameter passed the same value on every visible call (`identical-argument`), an optional parameter never passed (`never-passed`), or a defaulted identifier parameter (not an option key) passed a defined literal or object literal on every call (`unused-default`). The same value is the same literal, or the same `const` with a literal initializer or enum member (`value.kind` is `binding`). `option_key` names one key of an object-pattern parameter, such as `retries` in `{ retries = 3 }`. It reports only when it sees each caller, and never reports a function declared in a test file. Start with findings where `condition_reads` > 0: a condition tests the constant, so a branch cannot run. Read `inspected_call_sites` and intent before changing code. Keep a deliberate option, a test seam, or a sibling-API parameter. `--production` drops test callers. `--type-aware` adds `unused-default` for non-literal arguments excluding `undefined` and exported class methods (`Class.method`), with `evidence: "type-aware"` (a type does not prove a run-time value: check for `any` or casts). There is no auto-fix.

### Feature flag retirement

```bash
fallow flags --retirement --format json --quiet
```

Reports environment-variable gates (`process.env.FEATURE_*`), SDK calls from common flag providers, and config-object patterns, with flag locations, detection confidence, and a cross-reference against dead code. `--top N` limits the list. `--retirement` adds a `retirement` object with one row per flag, the reasons it can be retired (`single-read-site`, `test-only`, `literal-constant`, `identical-branches`, `empty-branch`, `guards-dead-code`, `defined-never-read`), and its age from git (`--flag-age blame|pickaxe|off`; blame gives a lower bound). Filter with `--reason <CODE>` and `--min-age <DAYS>`, order with `--sort age|sites|name`. `--flag-state <FILE>` reads an offline vendor export in one vendor-neutral schema and adds `fully-rolled-out`, `archived-in-vendor`, `missing-in-vendor` and `vendor-only`. With `--retirement`, `--save-regression-baseline <PATH>` and `--fail-on-regression --regression-baseline <PATH>` gate on `distinct_flags` (plus each `--reason` count), and the opt-in `--max-flag-age <DAYS>` fails on old flags. Every format works: compact prints `flag-retire:<reason>:<path>:<line>:<name>`, and SARIF and CodeClimate both use `fallow/flag-retirement-candidate`. The report is advisory: every action has `auto_fixable: false`, and a person decides what to remove.

### Per-owner health

```bash
fallow health --format json --quiet --group-by owner --score --ownership --save-snapshot .fallow/snapshot.json
```

`--group-by owner` partitions every metric by CODEOWNERS team (last-match-wins, GitHub semantics) with a native resolver, so there is no need to parse CODEOWNERS or aggregate per owner yourself. With `--score`, each `groups[]` entry carries a first-class `health_score` (`{ score, grade, penalties: { dead_files, complexity, p90_complexity, maintainability, unused_deps, circular_deps, unit_size, coupling, duplication } }`) alongside its own `vital_signs` and per-file `file_scores[]` (`complexity_density`, `maintainability_index`). Human output renders a `● Per-owner health` table (`score / grade / files / hot`). `--save-snapshot` records a point-in-time entry that `--trend` reads later. This one command replaces a hand-rolled CODEOWNERS-resolution + per-owner-aggregation + scoring script end to end.

Caveat for root-only path aliases: in monorepos where TypeScript path aliases (e.g. `@myorg/*`) are declared only in a root `tsconfig.base.json` that the per-package `tsconfig.json` files do not extend, imports through those aliases do not resolve, so dead-code signals (unused files/exports, and the `dead_files` penalty in the per-owner `health_score`) carry false positives. The complexity, maintainability, coupling, hotspot, and ownership signals are computed per file from the AST and git history and stay accurate regardless. Prefer `health` (not `dead-code`) for per-team quality tracking there.

### Baseline flags

`--save-regression-baseline` / `--regression-baseline` / `--fail-on-regression` / `--tolerance` are count-based gates for `dead-code`, `architecture`, bare combined mode, and `flags --retirement` (a flags baseline needs a PATH; without `--retirement` the options have no effect on `flags` and it warns). `--save-baseline` / `--baseline` are identity-based (track finding identity, fail on new). On bare `fallow` they hold the dead-code baseline only; set `baselines.health` and `baselines.duplication` in the config. `audit` rejects the global baseline flags and uses `--dead-code-baseline` / `--health-baseline` / `--duplication-baseline` instead.

Save counts to a separate file with `--save-regression-baseline counts.json`. Use `--regression-baseline counts.json` for the comparison.

The paths in `baselines.deadCode`, `baselines.health` and `baselines.duplication` can name one v4 file. Each save updates the selected analysis. Architecture shares the dead-code keys. Health compares function identities. If the analysis settings differ, the comparison exits with code 2. Run with the saved settings or save a new baseline after review.

Run `fallow migrate --from old.json` to print the converted baseline. Check the settings before you use it. If the old file lacks identities, save a new baseline from the original project revision.

### Impact history

`fallow project impact enable` is a one-time, user-owned local action; the agent-facing lines are read steps. History is stored per-project in the user's private config dir (never inside the repo, so no `.fallow/` or `.gitignore` changes); `fallow project impact default on` enables it for every project at once. The JSON report is read-only and is empty in CI (fallow never records there). The statusline uses only comparable whole-project scans for its trend; legacy changed-file history is labeled explicitly and shown without a trend.
