<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/fallow-rs/fallow/main/assets/logo-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/fallow-rs/fallow/main/assets/logo.svg">
    <img src="https://raw.githubusercontent.com/fallow-rs/fallow/main/assets/logo.svg" alt="fallow" width="290">
  </picture>
</p>

<p align="center">
  <strong>Keep TypeScript and JavaScript codebases clean without reading every line.</strong><br>
  One command catches dead code, duplication, architecture rule violations, import cycles, complexity hotspots, styling drift, and tests that miss bugs.<br>
  Gates pull requests on new problems only, enforces boundaries before and after edits, and feeds exact fixes to coding agents.
</p>

<p align="center">
  <a href="https://npmx.dev/package/fallow"><img src="https://img.shields.io/npm/v/fallow.svg" alt="npm"></a>
  <a href="https://npmx.dev/package/fallow"><img src="https://img.shields.io/npm/dm/fallow.svg" alt="npm downloads"></a>
  <a href="https://github.com/fallow-rs/fallow/actions/workflows/ci.yml"><img src="https://github.com/fallow-rs/fallow/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/fallow-rs/fallow/actions/workflows/coverage.yml"><img src="https://img.shields.io/endpoint?url=https://raw.githubusercontent.com/fallow-rs/fallow/badges/coverage.json" alt="Coverage"></a>
  <a href="https://app.codspeed.io/fallow-rs/fallow?utm_source=badge"><img src="https://img.shields.io/endpoint?url=https://codspeed.io/badge.json" alt="CodSpeed"></a>
  <a href="https://socket.dev/npm/package/fallow"><img src="https://img.shields.io/badge/socket-report-6e56cf" alt="Socket"></a>
  <a href="https://github.com/fallow-rs/fallow/blob/main/LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="MIT License"></a>
  <a href="https://www.bestpractices.dev/projects/15640"><img src="https://www.bestpractices.dev/projects/15640/baseline" alt="OpenSSF Baseline"></a>
</p>

<p align="center">
  <a href="https://fallow.tools/docs/">Docs</a> ·
  <a href="https://fallow.tools/docs/quickstart/">Quickstart</a> ·
  <a href="#in-your-terminal">Terminal</a> ·
  <a href="#in-pull-requests">Pull requests</a> ·
  <a href="#editors-and-integrations">Editors</a> ·
  <a href="#with-coding-agents">Agents</a> ·
  <a href="https://fallow.cloud">Fallow Cloud</a>
</p>

---

Run it in the root of any JS or TS project:

```bash
npx fallow
```

A pull request gate on a fictional storefront monorepo might look like this:

```
$ npx fallow audit --base HEAD~15
Audit scope: 73 changed files vs HEAD~15

● Circular dependencies (24)
  packages/storefront/src/orders/process.ts (6 cycles)
    → payment.ts → context.ts → process.ts

── Duplication ────────────────────────────────────
⚠ 185 lines (0.2%) duplicated across 6 files

● High complexity functions (28)
  packages/storefront/src/orders/payment.ts
    :566 processPayment CRITICAL
          32 ! cyclomatic   47 ! cognitive  203 lines

── Styling ────────────────────────────────────────
  font sizes mix 3 units (3 px, 2 rem, 1 em; candidate, standardize unless intentional)

✗ dead code: 68 issues · complexity: 28 findings · duplication: 7 clone groups · 73 changed files
  audit gate excluded 98 inherited findings (run with --gate all to enforce)
```

<sub>Illustrative output for a fictional project. The gate fails (exit code 1) on findings in changed files. Findings that existed before the change are excluded.</sub>

fallow runs in four places with the same config and the same findings:

| Where | Start with |
|---|---|
| [Your terminal](#in-your-terminal) | `npx fallow` |
| [Pull requests](#in-pull-requests) | `uses: fallow-rs/fallow@v4` |
| [Your editor](#editors-and-integrations) | The VS Code extension or `fallow-lsp` |
| [Coding agents](#with-coding-agents) | `npx fallow setup agent install` |

## What you get

| Result | Command | Details |
|---|---|---|
| Gate pull requests on new issues only | `fallow audit` | Checks changed files for new dead code, duplication, complexity, and styling drift, with a pass, warn, or fail result |
| Delete unused code safely | `fallow dead-code`, `fallow fix` | Finds unused files, exports, types, class and enum members, and dependencies, with dry-run auto-fix |
| Stop duplication | `fallow duplication`, `fallow similar-code` | Finds duplicated blocks across JS, TS, CSS, Vue, Svelte, and Astro, plus opt-in detection of functions with the same intent |
| Enforce architecture rules before and after edits | `fallow guard`, `fallow architecture` | Shows which boundary and policy rules apply before editing (`guard`), then checks import cycles, custom boundaries, presets (`bulletproof`, `layered`, `hexagonal`, `feature-sliced`, `deep-modules`), and rule packs (`architecture`) |
| Keep code easy to change | `fallow health` | Flags complexity hotspots, high-churn files, refactoring targets, and a 0 to 100 health score |
| Keep styling consistent | `fallow health --css` | Flags off-system values and styling drift in CSS and CSS-in-JS |
| Find changes your tests miss | `fallow mutation` | Mutates source code and runs your test suite to expose untested behavior (opt-in) |
| Audit risk, flags, and structure | `fallow security`, `fallow flags`, `fallow viz` | Ranks reachable security candidates (opt-in), lists feature flags, and opens an interactive HTML project map |

Add `--type-aware` when you need exact TypeScript symbol identity across aliases, re-exports, and packages ([how type-aware analysis works](docs/type-aware-analysis.md)). Default static analysis needs no `tsc` pass and no Node.js runtime; the optional `--type-aware` companion (`fallow-type-aware`) uses TypeScript 7 and needs Node.js 20 or later. A Homebrew, `cargo install`, or release-archive binary installs the type-aware companion with `fallow setup type-aware setup`. You can also merge production [runtime coverage](https://fallow.tools/docs/analysis/runtime-coverage/) into health and audit reports.

Run `fallow schema` for the machine-readable list of commands, flags, output formats, and exit codes, or browse the [CLI reference](https://fallow.tools/docs/cli/global-flags/).

## How fallow compares

| Tool | Scope | How it fits with fallow |
|---|---|---|
| **Knip** | Dead code and unused dependencies in Node.js | Fallow covers dead code plus duplication, architecture boundaries, complexity, styling drift, and changed-file PR gates (`fallow audit`) in one Rust binary. Use `npx fallow migrate` to convert `knip.json` ([migration guide](https://fallow.tools/docs/migration/from-knip/)). |
| **Biome and Oxlint** | Single-file linting and formatting | Complementary. Keep Biome or Oxlint (plus `tsc --noEmit`) for file-level rules and types; add fallow for whole-project reachability, duplication, cycles, and boundaries ([fallow and linters](https://fallow.tools/docs/explanations/fallow-vs-linters/)). |
| **jscpd** | Copy-paste duplication detection | Fallow detects exact, structural, and loose duplication (`fallow duplication`) in the same module-graph pass as dead code and health checks ([migration guide](https://fallow.tools/docs/migration/from-jscpd/)). |
| **dependency-cruiser and Sheriff** | Import graphs and module boundaries | Fallow enforces import cycles, custom boundaries, and architecture presets (`fallow architecture`) and checks rules before edits with `fallow guard` ([migration guide](https://fallow.tools/docs/migration/from-dependency-cruiser/)). |
| **SonarQube and SonarCloud** | Hosted multi-language quality gates | Fallow runs locally and in CI with no server or account. `fallow audit` gates pull requests on newly introduced findings only (`--gate new-only`). |

## Why it works in real repos

- **Finishes in seconds on large monorepos.** Scans the 20,558-file Next.js monorepo in 2.95s. Measured on fallow 2.100.0; see [BENCHMARKS.md](BENCHMARKS.md) and [CodSpeed](https://app.codspeed.io/fallow-rs/fallow). Needs no `tsc` pass and no Node.js runtime for static checks.
- **Zero config for real stacks.** Over 150 built-in [framework plugins](https://fallow.tools/docs/frameworks/built-in/) understand Next.js, Vite, Nuxt, Astro, SvelteKit, Angular, Vitest, and workspaces in npm, yarn, and pnpm out of the box (`--workspace <name>` scopes one package).
- **Safe to add to legacy codebases on day one.** `fallow audit` fails only on problems introduced by the current branch. Full runs accept baseline files so older debt does not block merges.
- **Made for both humans and coding agents.** Deterministic findings, stable fingerprints, typed JSON (`--format json`), documented exit codes, a published [output schema](docs/output-schema.json), and one-command setup (`fallow setup agent install`) for Claude Code, Codex, Grok Build (formerly Cursor), OpenCode, Gemini CLI, and GitHub Copilot.
- **Runs locally.** Nothing leaves your machine or CI runner. Static checks use no AI (only the opt-in `similar-code` command downloads a pinned local model). Telemetry is opt-in ([what fallow collects](docs/telemetry.md)).

## In your terminal

```bash
npx fallow                  # health, duplication, architecture and unused code in one run
npx fallow audit            # only the findings that your change introduces
npx fallow fix --dry-run    # preview the auto-fixes, then run `npx fallow fix`
npx fallow health --score   # health score with the largest deductions
npx fallow dead-code --trace src/api.ts:client   # prove an export is unused before you delete it
```

To keep fallow in the project, install it as a dev dependency:

```bash
npm install --save-dev fallow
```

The npm package includes the `fallow`, `fallow-lsp`, and `fallow-mcp` launchers. For pnpm, yarn, `cargo install fallow-cli`, and Docker, see the [installation guide](https://fallow.tools/docs/installation/).

To run fallow in a container on Linux, build the image from this repository. Then run it in your project as the owner of the checkout:

```bash
docker build -t fallow https://github.com/fallow-rs/fallow.git
docker run --rm --user "$(id -u):$(id -g)" -e HOME=/tmp -v "$PWD:/workspace" fallow audit
```

Without `--user`, the container runs as root. Git then refuses a checkout that another user owns, and a command that needs Git, such as `fallow audit`, exits with code 2. Do not turn off this ownership check with `safe.directory '*'`. `HOME=/tmp` gives that user a writable directory for the Corepack cache.

To check each commit before it leaves your machine, install the managed pre-commit hook:

```bash
npx fallow setup hooks install --target git
```

## Adopt fallow on an existing codebase

You do not have to fix every finding before you add fallow to CI.

1. Run `npx fallow setup recommend`. It detects the stack and proposes a config. It changes no files.
2. Use `fallow audit` in pull requests. It compares each pull request with its base branch and blocks only the findings that the pull request adds. It needs no baseline file.
3. For full runs of `fallow`, `dead-code`, `duplication`, or `health`, save one baseline for each analysis: `npx fallow dead-code --save-baseline fallow-baselines/dead-code.json`, and the same for `health` and `duplication`. Set the files in `baselines.deadCode`, `baselines.health` and `baselines.duplication` in the config. Then only new findings fail.
4. Reduce the backlog when your team has time. `fallow fix --dry-run` shows the fixes and changes no files. `fallow fix` applies them.

If findings are caused by missing entry points or generated files, add the missing entry points and exclude the generated files in the config:

```json
{
  "$schema": "./node_modules/fallow/schema.json",
  "entry": ["src/cli.ts"],
  "ignorePatterns": ["**/*.generated.ts"]
}
```

To keep an intentional export, add a suppression comment:

```ts
// fallow-ignore-next-line unused-export -- kept for plugin consumers
export const keepThis = 1;
```

`// fallow-ignore-file <rule>` suppresses a whole file. JSDoc tags (`@public`, `@internal`) keep intentional library API quiet; `keepExportTags` selects which tags do. `npx fallow project suppressions` lists every suppression in the project.

The [adoption guide](https://fallow.tools/docs/adoption/) shows the staged path. [Configuration](https://fallow.tools/docs/configuration/overview/) has the full reference.

## In pull requests

GitHub Actions:

```yaml
- uses: actions/checkout@v4
  with:
    fetch-depth: 0
- uses: fallow-rs/fallow@v4
  with:
    command: audit
```

GitLab CI:

```yaml
include:
  - remote: 'https://raw.githubusercontent.com/fallow-rs/fallow/v4.2.0/ci/gitlab-ci.yml'

fallow:
  extends: .fallow
```

`fetch-depth: 0` is the recommended setup. A default shallow checkout also works for `command: audit`: the Action fetches the commits that it needs to find the merge base. Run the audit on `pull_request` events. A `push` or `schedule` event has no base commit, so the audit checks nothing and the Action shows a warning. To audit a push, set `changed-since: ${{ github.event.before }}`. On the first push of a branch, that value is all zeros and the audit exits with code 2.

To start in report-only mode, add `report-only: true`. Remove it when the team is ready for a gate. With `command: audit`, a pull request fails only on findings that it introduces. Without `command: audit`, the Action runs all selected analyses. By default, `findings-gate` is true and `fail-on-findings` is false. Set `fail-on-findings: true` to make warnings fail the job. In a pull request, the Action scopes the analysis to the changed files, so its output can differ from a full local run.

The Action installs the latest fallow 4 release. The version in `package.json` does not change this. To use the same version in CI and on your machine, set the Action input `version` to that exact version. It can post a PR comment and inline review comments, and it can upload SARIF to GitHub Code Scanning. Other output formats are CodeClimate, GitHub annotations, and Markdown. The GitLab template URL names a release tag, because GitLab includes a file from a fixed ref. The [CI guide](https://fallow.tools/docs/integrations/ci/) covers inputs, permissions, and a staged rollout.

For a PR comment or review comments, give the job these permissions. `id-token: write` is optional: it lets the Action post as the fallow bot. Without it, the comments come from `github-actions[bot]`.

```yaml
permissions:
  contents: read
  id-token: write
  pull-requests: write
  checks: write
```

Fallow enforces the same analysis gates in every output format. Exit code 0 means no enforced gate failed. Exit code 1 means the analysis completed and an enforced gate failed. For example, `fallow health --score --min-score 95` exits 1 for a score below 95, even without health findings.

In JSON, check `gate_outcomes` for a gate with `status: "fail"` and `enforced: true`. Use `--report-only` to keep the verdicts without enforcement. To fail an audit on new warnings too, pass `--fail-on-findings` or set `audit.failOnFindings: true`. Check for exit code 2 even if Fallow returns a report.

<details>
<summary>All exit codes and the JSON error format</summary>

| Exit code | Meaning |
|---|---|
| 0 | No enforced gate failed |
| 1 | An enforced analysis gate failed |
| 2 | Invalid input, an execution error or an incomplete required comparison |
| 3 | A requested resource is unavailable, for example when `fallow config show --path` finds no config |
| 8 | A security candidate matched `--gate new` or `--gate newly-reachable` on `fallow security` |
| 4 to 7, 10 to 13 | Runtime coverage, license, network, and upload errors |

With `--format json`, Fallow writes errors to stdout with fields such as `{"error": true, "message": "...", "exit_code": 2}`. An incomplete comparison can return a report with a skipped gate instead.

</details>

## Editors and integrations

- The [VS Code extension](https://fallow.tools/docs/integrations/vscode/) shows findings in the editor.
- `fallow-lsp` gives diagnostics, hover, code actions, and code lenses in any LSP editor. [`editors/`](editors/) has setups for [JetBrains IDEs](editors/jetbrains/README.md), Zed, and [Neovim](https://fallow.tools/docs/integrations/neovim/).
- The Node API [`@fallow-cli/fallow-node`](https://fallow.tools/docs/integrations/node-bindings/) exports `analyze`, `audit`, `guard`, `impactClosure`, `inspect`, `project`, `security`, and `similarCode`. The [package API reference](crates/napi/README.md) has the options and return types.
- `fallow health --format badge > badge.svg` writes a [health badge](https://fallow.tools/docs/integrations/badges/) for your README.

## With coding agents

```bash
npx fallow setup agent install --dry-run   # show the plan
npx fallow setup agent install             # apply it
```

`fallow setup agent install` sets up the agents that it detects (Claude Code, Codex, Grok Build, OpenCode, Gemini CLI, and GitHub Copilot) in one pass. It writes an `AGENTS.md` guide (plus `CLAUDE.md` and `GEMINI.md` imports when applicable), installs the `fallow` and `fallow-setup` skills, registers the MCP server, and adds a gate on `git commit` and `git push` where supported. Run `npx fallow setup agent status` to see these changes. Run `npx fallow setup agent uninstall` to remove them.

To register only the [MCP server](https://fallow.tools/docs/integrations/mcp/):

```json
{ "mcpServers": { "fallow": { "command": "npx", "args": ["--yes", "--package", "fallow", "fallow-mcp"] } } }
```

`--package fallow` selects the npm package that provides the `fallow-mcp` launcher.

Scripts and agents that call the CLI directly add `--format json --quiet`. Each command then writes one typed JSON document to stdout:

- A root `kind` field names the analysis that made the document.
- Each finding has an `actions[]` array and an `auto_fixable` flag, so a script knows what `fallow fix` can do.
- Root `next_steps[]` suggestions are commands that run as written.
- The types ship as `fallow/types`, and [docs/output-schema.json](docs/output-schema.json) is the full schema.

Do not run `fallow watch` in an agent loop, because it does not exit.

Exit codes and the JSON error format are in [In pull requests](#in-pull-requests). The [agent skills guide](https://fallow.tools/docs/integrations/agent-skills/) has the details.

## Production runtime coverage

Static analysis shows what is reachable in code, not what runs in production. [Fallow Cloud](https://fallow.cloud) adds live production call counts and CPU profiles per deployment across Node, Bun, Deno, serverless, and browsers:

- Confirm dead code has zero production calls over 7, 30, or 90 days before you delete it.
- Feed production call counts and CPU hotspots to coding agents over hosted MCP, and verify speedups after deploy ([CPU feedback loop](https://fallow.tools/docs/cloud/agent-perf-loop/)).

The static CLI stays free and open source under the MIT license, with no account required. Fallow Cloud includes Solo Free ($0 per month for 1 seat and 1 project), a free plan for public open-source GitHub repositories (up to 10 seats), Team ($20 per seat per month after a 30-day trial starting on the first production payload), and custom Factory and Enterprise plans. See [fallow.cloud/pricing](https://fallow.cloud/pricing) for current plan limits.

## Migrate existing config

`npx fallow migrate` converts knip, jscpd, and stylelint config into fallow config. The migration guides for [knip](https://fallow.tools/docs/migration/from-knip/) and [jscpd](https://fallow.tools/docs/migration/from-jscpd/) show each step.

## Contributing

To report a missing framework plugin or a false positive, [open an issue](https://github.com/fallow-rs/fallow/issues). [CONTRIBUTING.md](CONTRIBUTING.md) covers the development setup, [ROADMAP.md](ROADMAP.md) tracks upcoming work, [SECURITY.md](SECURITY.md) has the security policy, and [docs/README.md](docs/README.md) is the entry point for maintainer documentation.

Thank you to everyone who contributes code, bug reports and ideas.

<a href="https://github.com/fallow-rs/fallow/blob/badges/CONTRIBUTORS.md">
  <img src="https://raw.githubusercontent.com/fallow-rs/fallow/badges/contributors.png" alt="Contributors, including people who open issues. Follow the link for their names.">
</a>

## Sponsors

Sponsored by [Neon](https://neon.com). If fallow helps your team, you can support its development through [GitHub Sponsors](https://github.com/sponsors/fallow-rs).

<p>
  <a href="https://neon.com">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/fallow-rs/fallow/main/assets/sponsors/neon-dark.svg">
      <source media="(prefers-color-scheme: light)" srcset="https://raw.githubusercontent.com/fallow-rs/fallow/main/assets/sponsors/neon-light.svg">
      <img src="https://raw.githubusercontent.com/fallow-rs/fallow/main/assets/sponsors/neon-light.svg" alt="Sponsored by Neon" width="160">
    </picture>
  </a>
</p>

## License

MIT. See [LICENSE](LICENSE).
