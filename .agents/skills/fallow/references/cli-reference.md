# Fallow CLI Reference

The command catalogue of the fallow CLI. Each command and each shared topic has its own file under `cli/`, with the complete flag specifications. Read only the file of the command that you need.

## Reference files

| File | Covers |
|------|--------|
| [`cli/dead-code.md`](cli/dead-code.md) | `dead-code`: Dead Code Analysis |
| [`cli/architecture.md`](cli/architecture.md) | `architecture`: Cycles, Boundaries and Policy Rules |
| [`cli/duplication.md`](cli/duplication.md) | `duplication`: Duplication Detection |
| [`cli/fix.md`](cli/fix.md) | `fix`: Auto-Remove Unused Code |
| [`cli/list.md`](cli/list.md) | `project info`, `project workspaces` and `project boundaries` |
| [`cli/init.md`](cli/init.md) | `init`: Config Generation |
| [`cli/hooks.md`](cli/hooks.md) | `hooks`: Managed Hook Status And Installation |
| [`cli/agent.md`](cli/agent.md) | `agent`: One-Pass Agent Onboarding |
| [`cli/migrate.md`](cli/migrate.md) | `migrate`: Config Migration |
| [`cli/health.md`](cli/health.md) | `health`: Function Complexity and File Health Analysis |
| [`cli/audit.md`](cli/audit.md) | `audit`: Changed-File Quality Gate |
| [`cli/flags.md`](cli/flags.md) | `flags`: Feature Flag Detection |
| [`cli/security.md`](cli/security.md) | `security`: Security Candidate Detection |
| [`cli/inspect.md`](cli/inspect.md) | `inspect`: Target Evidence Bundle |
| [`cli/trace.md`](cli/trace.md) | `trace`: Symbol Call Chains |
| [`cli/decision-surface.md`](cli/decision-surface.md) | `decision-surface`: Structural Decisions |
| [`cli/explain.md`](cli/explain.md) | `explain`: Rule Explanation |
| [`cli/schema.md`](cli/schema.md) | `schema`: Capability Manifest |
| [`cli/plugin-check.md`](cli/plugin-check.md) | `plugin-check`: Verify external plugins |
| [`cli/cloud.md`](cli/cloud.md) | `cloud`: Log In to Fallow Cloud |
| [`cli/license.md`](cli/license.md) | `license`: Manage the Fallow Cloud License |
| [`cli/telemetry.md`](cli/telemetry.md) | `telemetry`: Opt-in Product Telemetry |
| [`cli/impact.md`](cli/impact.md) | `impact`: Local Impact History |
| [`cli/coverage.md`](cli/coverage.md) | `coverage`: Production-Coverage Workflow |
| [`cli/config.md`](cli/config.md) | `config show` |
| [`cli/global-flags.md`](cli/global-flags.md) | Global Flags |
| [`cli/environment-variables.md`](cli/environment-variables.md) | Environment Variables |
| [`cli/output-formats.md`](cli/output-formats.md) | Output Formats |
| [`cli/mutation.md`](cli/mutation.md) | `mutation --kill-matrix`: Redundant test evidence |
| [`cli/ci.md`](cli/ci.md) | `ci`: Provider-Aware Review Automation |
| [`cli/ci-integration.md`](cli/ci-integration.md) | CI Integration |
| [`cli/json-output.md`](cli/json-output.md) | JSON Output Structure |
| [`cli/configuration.md`](cli/configuration.md) | Configuration File Format |
| [`cli/inline-suppression.md`](cli/inline-suppression.md) | Inline Suppression Comments |

## Commands

Every fallow command with its purpose and key flags. The table is regenerated from `fallow schema` by scripts/generate-agent-docs.mjs; edit the curated Purpose cells in place, never the identity columns.

<!-- generated:commands:start -->
| Command | Purpose | Key Flags |
|---|---|---|
| `fallow` | Run full codebase analysis: cleanup + duplication + health (default) | `--only-analyses`, `--skip-analyses`, `--production`, `--production-dead-code`, `--production-health`, `--production-duplication`, `--ci`, `--fail-on-findings`, `--group-by`, `--summary`, `--fail-on-regression`, `--tolerance`, `--regression-baseline`, `--save-regression-baseline`, `--include-entry-exports` |
| `cloud` | Log in to Fallow Cloud with the device flow and store a read-only API key (login, logout) | `login --machine-name <name>`, `login --api-url <url>`, `logout` |
| `ci` | CI helpers for PR/MR feedback envelopes |  |
| `ci reconcile-review` | Resolve stale review threads on a PR/MR by joining a typed review envelope (`--format review-github` / `review-gitlab`) against the provider's existing comments + threads. Posts an idempotent "Resolved in `<sha>`" follow-up per stale fingerprint, marker keyed on (fingerprint, short-sha) so re-runs on the same commit don't duplicate. A failed provider mutation blocks only the rest of that fingerprint's lifecycle, so every other stale fingerprint still resolves in the same run; JSON can include `apply_hint`, `failed_fingerprints`, and `unapplied_fingerprints` when `apply_errors` is non-empty. `ci post-review` reports the same three fields for the reconcile pass it runs after posting. | `--provider`, `--pr` (GH) / `--mr` (GL), `--repo` / `--project-id`, `--api-url`, `--envelope`, `--dry-run` |
| `feedback` | Send feedback to the Fallow maintainers as a GitHub issue | `message`, `--type`, `--impact`, `--task`, `--command`, `--expected`, `--actual`, `--agent` |
| `telemetry` | Manage opt-in, off-by-default product telemetry (never collects code, paths, or names). Agents must not enable it; only the user may | `status`, `enable`, `disable`, `inspect --example` |
| `dead-code` | Dead code analysis | `--only-rules`, `--skip-rules`, `--include-duplication`, `--trace`, `--trace-file`, `--trace-dependency`, `--impact-closure`, `--symbol-impact`, `--changed-since`, `--changed-workspaces`, `--production`, `--file`, `--include-entry-exports`, `--ci`, `--group-by`, `--summary`, `--fail-on-regression`, `--tolerance`, `--regression-baseline`, `--save-regression-baseline` |
| `architecture` | Check import cycles, boundaries and policy rules; optionally inventory shared-state access | `--only-rules`, `--skip-rules`, `--shared-state`, `--file`, `--finding-id`, `path` |
| `watch` | Watch for changes and re-run analysis | `--no-clear` |
| `doctor` | Diagnose project readiness without analysis or mutation |  |
| `similar-code` | Find semantically similar functions with a pinned local model (opt-in) | `--threshold`, `--min-lines`, `--top`, `--file` |
| `mutation` | Measure how well the tests detect changes in the code (opt-in) | `--all`, `--plan`, `--skipped`, `--max-mutants`, `--mutants-per-line`, `--function-scope`, `--time-budget`, `--mutant-time-cap`, `--setup-timeout`, `--concurrency`, `--runtime`, `--runner-config`, `--runner-project`, `--allow-dirty`, `--allow-side-effects` |
| `inspect` | Compose one evidence bundle for a file or exported symbol, with optional Fallow Cloud production data | `--file <path>`, `--symbol <file>:<export>`, `--cloud`, `--repo <owner/repo>` |
| `trace` | Trace a symbol's call chain, or with `--path` the shortest import path between two modules (best-effort, syntactic; OFF the ranked path) | `symbol`, `--path <FROM> <TO>`, `--eager-only`, `--callers`, `--callees`, `--depth` |
| `fix` | Auto-remove unused exports/deps | `--dry-run`, `--plan`, `--restore-journal`, `--discard-journal`, `--yes`, `--no-create-config` |
| `init` | Generate config file, AGENTS.md agent guide, or pre-commit hook | `--toml`, `--agents`, `--hooks`, `--decline` |
| `guard` | Show which architecture rules apply to files before changing them | `files` |
| `duplication` | Code duplication detection | `--only-rules`, `--skip-rules`, `--mode`, `--near`, `--threshold`, `--top`, `--changed-since`, `--workspace`, `--changed-workspaces`, `--skip-local`, `--cross-language`, `--ignore-imports`, `--explain-skipped`, `--fail-on-regression`, `--tolerance`, `--regression-baseline`, `--save-regression-baseline` |
| `health` | Function complexity analysis (also covers component templates as synthetic `<template>` findings: Angular external `.html` files via `templateUrl` AND inline `@Component({ template: \`...\` })` literals, plus Vue, Svelte and Astro single-file components; suppress an Angular external template with `<!-- fallow-ignore-file complexity -->` at the top of the `.html` file, an Angular inline template with `// fallow-ignore-next-line complexity` directly above the `@Component` decorator, and a `.svelte` / `.vue` / `.astro` template with `<!-- fallow-ignore-next-line complexity -->` on the line immediately above the reported line) | `--complexity`, `--max-cyclomatic`, `--max-cognitive`, `--max-crap`, `--max-file-lines`, `--top`, `--sort`, `--file-scores`, `--hotspots`, `--ownership`, `--ownership-emails`, `--targets`, `--effort`, `--score`, `--min-score`, `--since`, `--min-commits`, `--save-snapshot`, `--trend`, `--coverage-gaps`, `--coverage`, `--coverage-root`, `--runtime-coverage`, `--min-invocations-hot`, `--min-observation-volume`, `--low-traffic-threshold`, `--css`, `--complexity-breakdown`, `--min-severity`, `--report-only`, `--workspace`, `--changed-workspaces`, `--baseline`, `--save-baseline`, `--only-rules`, `--skip-rules` |
| `flags` | Detect feature flag patterns (env vars, SDK calls, config objects) | `--top`, `--retirement`, `--reason`, `--min-age`, `--flag-state`, `--max-flag-age` |
| `explain` | Explain one rule without running analysis | `<rule>`, `--format json` |
| `audit` | Combined dead-code + complexity + duplication + styling for changed files, returns a verdict. Use `fallow audit --brief` for an advisory report | `--base`, `--gate`, `--brief`, `--max-decisions`, `--walkthrough-guide`, `--walkthrough-file`, `--show-deprioritized`, `--production`, `--production-dead-code`, `--production-health`, `--production-duplication`, `--workspace`, `--changed-workspaces`, `--ci`, `--fail-on-findings`, `--explain`, `--explain-skipped`, `--dead-code-baseline`, `--health-baseline`, `--duplication-baseline`, `--max-crap`, `--coverage`, `--coverage-root`, `--only-analyses`, `--skip-analyses`, `--no-css`, `--css-deep`, `--no-css-deep`, `--include-entry-exports` |
| `security` | Report the four default categories and other source-backed matches. Use `--candidates` for every enabled rule or list codes or groups in `security.candidates`. An explicit `off` always wins over command defaults. Enable `hardcoded-secret` and `secret-to-network` individually with `warn` or `error`. Suppress related findings with `// fallow-ignore-file security-sinks` or `// fallow-ignore-file server-leaks`. Add local request object names with `security.requestReceivers`. | `--format human\|json\|sarif`, `--changed-since`, `--file`, `--diff-file`, `--workspace`, `--changed-workspaces`, `--candidates`, `--surface`, `--ci`, `--fail-on-findings`, `--sarif-file`, `--summary`, `--only-rules`, `--skip-rules` |
| `report` | Render a saved `--format json` results file in another format without re-running analysis (analyze once, render annotations and the job summary from the same file). With a CI format or `sarif`, `--mutation-report` adds a saved `fallow mutation --format json` report, and `--mutation-not-run` states why mutation testing did not run. | `--from`, `--changed-files`, `--mutation-report`, `--mutation-not-run` |
| `schema` | Print the capability manifest or a JSON schema for `config`, `plugin` or `rule-pack` | `--cli-reference` |
| `migrate` | Convert knip/jscpd config | `--dry-run`, `--from PATH` |
| `license` | Manage the local license JWT for continuous/cloud runtime monitoring (activate, status, refresh, deactivate) | `activate --trial --email <addr>`, `activate --from-file`, `activate --stdin`, `status`, `refresh`, `deactivate` |
| `coverage` | Runtime coverage setup, focused analysis, and cloud inventory workflow helper | `setup`, `setup --yes`, `setup --non-interactive`, `analyze --runtime-coverage <path>`, `analyze --cloud --repo owner/repo`, `upload-inventory` |
| `coverage upload-source-maps` | Upload build source maps from CI so bundled runtime coverage resolves to original source paths. Retries 429 `Retry-After` and transient gateway failures. Use `FALLOW_CA_BUNDLE` for complete custom PEM trust bundles. | `--dir dist`, `--git-sha <sha>`, `--repo <name>`, `--strip-path=false`, `--dry-run` |
| `viz` | Render the codebase as a self-contained interactive HTML map (treemap + import graph) with six primary lenses (Overview, Unused, Duplication, Architecture, Health, Security) and Dependencies, Frameworks, Styling, and Feature flags under an adaptive More menu, each with click-through detail panels. Every lens carries an availability state (complete, disabled, not applicable, unavailable) next to its count, so an analysis that did not run reads as missing data instead of as zero findings. Or emit the import graph as text. Read-only. | `--out <path>`, `--no-open`, `--viz-format html\|dot\|mermaid`, `--root`, `--config`, `--production`, `--no-cache` |
| `setup` | Set up hooks, coding agents, CI templates and type-aware analysis |  |
| `setup type-aware` | Inspect the optional TypeScript semantic companion |  |
| `setup hooks` | Inspect, install, or remove fallow-managed Git and agent hooks | `status`, `install --target git`, `install --target agent`, `uninstall --target git`, `uninstall --target agent` |
| `setup agent` | Wire fallow into Claude Code, Codex, or Grok Build (formerly Cursor) in one pass: AGENTS.md guide, skill, MCP server, commit/push gate; `status` and `uninstall` cover the same surfaces | `install --harness auto\|claude\|codex\|grok`, `install --dry-run`, `install --approve`, `install --without <guide\|skill\|mcp\|hooks>`, `install --guardrails\|--no-guardrails`, `status`, `uninstall` |
| `setup recommend` | Recommend a project-tailored config for an agent to author |  |
| `setup ci-template` | Print or vendor CI integration templates |  |
| `config` | Use `fallow config show` to print the configuration. |  |
| `config plugins` | Dry-run external plugins: reports activation + what each `manifestEntries` rule matched/seeded/warned. Verify a `fallow-plugin-*.jsonc` before a full run. Always exits 0. | `--format json`, `--root` |
| `config rule-pack` | Manage declarative rule packs (policy-as-code) |  |
| `config show` | Show the loaded config path and resolved config (verifies which `.fallowrc.json` is in effect); `--resolved` shows each decision of a run and its cause | `--path`, `--resolved`, `--for`, `--only-analyses`, `--skip-analyses`, `--production-dead-code`, `--production-health`, `--production-duplication` |
| `config cache` | Inspect, prune or clear reusable audit base snapshots |  |
| `config baselines` | `config baselines prune --only-analyses dead-code` removes fixed findings from the dead-code baseline and adds no entries | `prune --check`, `prune --only-analyses dead-code`, `prune --dead-code-baseline`, `prune --health-baseline`, `prune --duplication-baseline`, `prune --production`, `prune --include-entry-exports` |
| `project` | Inspect project files, workspaces, boundaries, suppressions and impact |  |
| `project info` | Inspect project structure | `--files`, `--entry-points`, `--plugins`, `--entry-weight`, `--affected-tests`, `--committed-only`, `--workflow-paths` |
| `project boundaries` | Inspect boundary zones and rules | (no flags) |
| `project workspaces` | Inspect monorepo workspaces + discovery diagnostics | (no flags) |
| `project suppressions` | List active fallow-ignore suppression markers (read-only inventory) | `--file` |
| `project impact` | Show what fallow has done for you: how many findings it is surfacing, the trend since the last recorded run, and how many commits it contained at the pre-commit gate | `--all`, `--sort`, `--limit` |

Run `fallow <command> --help` for the full flag list per command (see also the per-command files under references/cli/).
<!-- generated:commands:end -->
