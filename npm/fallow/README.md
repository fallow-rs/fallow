# fallow

**Keep TypeScript and JavaScript codebases clean without reading every line.**

One command catches dead code, duplication, architecture rule violations, import cycles, complexity hotspots, styling drift, and tests that miss bugs (`fallow mutation`). It runs in seconds with no TypeScript compiler and no config to start, gates pull requests on new problems only, and feeds exact findings and auto-fixes to your terminal, editor, and coding agents. [Fallow Cloud](https://fallow.cloud) optionally adds production coverage to show which functions actually run in production.

[![CI](https://github.com/fallow-rs/fallow/actions/workflows/ci.yml/badge.svg)](https://github.com/fallow-rs/fallow/actions/workflows/ci.yml)
[![npm](https://img.shields.io/npm/v/fallow.svg)](https://npmx.dev/package/fallow)
[![MIT License](https://img.shields.io/badge/license-MIT-blue.svg)](https://github.com/fallow-rs/fallow/blob/main/LICENSE)

## Install

```bash
npm install --save-dev fallow   # or: pnpm add -D fallow / yarn add -D fallow
```

This installs the `fallow` CLI plus the `fallow-lsp` and `fallow-mcp` launchers, so editor and agent integrations resolve the project-local binary instead of whatever happens to be on `PATH`. The npm launcher requires Node.js 22 or later. Standalone binaries, `cargo install fallow-cli`, and Docker run static analysis with no Node.js runtime and no `tsc` pass. For one-off use, run `npx fallow` without installing. See the [installation guide](https://fallow.tools/docs/installation/).

## Quick start

```bash
npx fallow                       # Dead code, architecture, duplication and health
npx fallow audit                 # Gate only what a PR changed: verdict pass/warn/fail
npx fallow health --score        # 0 to 100 health score with a letter grade
npx fallow duplication           # Modes: exact (default), structural, loose
npx fallow fix --dry-run         # Preview automatic cleanup
```

## Output and exit codes

Use `--format json --quiet` for a JSON report on stdout. Bare `fallow` enforces the same gates in human and machine formats. By default, an error-severity finding fails the gate and Fallow exits 1. Fallow exits 0 if no enforced gate fails.

Use `--report-only` to keep the verdicts in `gate_outcomes` with `enforced: false`. Fallow then exits 0 on findings. Invalid input, execution errors and incomplete required comparisons still return 2. See `exit_codes` in the output of `fallow schema` for the full list.

Parsing the output in TypeScript? Import the typed shapes, version-pinned to the CLI you install:

```ts
import type { CheckOutput, FallowJsonOutput } from "fallow/types";
```

In a dead-code report, read `findings[].actions[]` for each finding. The `auto_fixable` flag tells you which actions `fallow fix` can apply. See the [full contract](https://fallow.tools/docs/).

## What fallow reports

- Unused files, exports, types, enum and class members, and dependencies
- Circular dependencies and re-export cycles
- Code duplication as clone families in `exact` (default), `structural` or `loose` mode
- Complexity hotspots and a 0 to 100 health score
- Architecture boundary violations, with zero-config presets
- Design-system styling drift for CSS and CSS-in-JS (Sass/Less, CSS Modules, Tailwind, styled-components, Emotion, and more)
- A changed-file PR gate with per-finding attribution (`fallow audit`)
- Optional TypeScript checker evidence for exact symbol use, affected files, targeted tests, cross-file private type leaks, and public-signature coupling (`--type-aware`)
- Optional production coverage with [Fallow Cloud](https://fallow.cloud): hot paths, cold code, CPU profiles, and runtime-weighted health

### Optional TypeScript semantic evidence

Default static analysis runs locally with no `tsc` pass. Use `--type-aware` when a
cleanup or refactor needs exact checker-backed identity across aliases,
re-exports, packages, or tests. It needs the `fallow-type-aware` companion at
the same version as `fallow`, which brings TypeScript 7:

```bash
npm install --save-dev fallow-type-aware@<fallow version>
npx fallow dead-code --only-rules unused-class-member --type-aware --format json --quiet
npx fallow fix --type-aware --dry-run --format json --quiet
npx fallow dead-code --type-aware --symbol-impact src/api.ts:Client --format json --quiet
npx fallow health --type-aware --type-coupling --format json --quiet
```

This complements `tsc --noEmit` and Oxlint. It does not emit compiler
diagnostics or duplicate local typed lint rules. If the optional companion
cannot prove a result safely, fallow retains the finding and reports why.
Required interface, abstract, and override members are removed from the
findings. A class member is automatically fixable only with complete
closed-world evidence and a matching declaration guard.

## How fallow compares

| Tool | Scope | How it fits with fallow |
|---|---|---|
| **Knip** | Dead code and unused dependencies | Fallow combines dead code (`fallow dead-code`), duplication (`fallow duplication`), architecture boundaries, complexity, styling drift, and changed-file PR gates (`fallow audit`) in one Rust binary. Migrate `knip.json` with `npx fallow migrate`. |
| **Biome and Oxlint** | Single-file linting and formatting | Complementary. Run Biome or Oxlint (and `tsc --noEmit`) for file-level lint, formatting, and types; add fallow for whole-project reachability, duplication, cycles, and boundaries. |
| **jscpd** | Copy-paste duplication | Fallow runs `fallow duplication` in the same module-graph pass as dead code and health checks, with `npx fallow migrate` support for `.jscpd.json`. |
| **dependency-cruiser and Sheriff** | Import graphs and boundaries | Fallow checks import cycles and module boundaries (`fallow architecture`) and previews applicable rules before edits with `fallow guard`. |
| **SonarQube and SonarCloud** | Hosted quality gates | Fallow runs locally and in CI with no server or account. `fallow audit` gates pull requests on newly introduced findings only. |

## Built for agents

Agents can query symbol importers, usage evidence, PR changes, and available cleanup actions.

The bundled `fallow-mcp` server lives in `node_modules/.bin/` when installed as a devDependency, so launch it through your package manager's runner:

```json
{
  "mcpServers": {
    "fallow": {
      "command": "npx",
      "args": ["--yes", "--package", "fallow", "fallow-mcp"]
    }
  }
}
```

`--package fallow` selects the npm package that provides the `fallow-mcp` launcher. For a project-local install, use `"command": "pnpm"` with `"args": ["exec", "fallow-mcp"]`, or `"command": "yarn"` with `"args": ["fallow-mcp"]`. A globally installed `fallow-mcp` works as `"command": "fallow-mcp"` directly. See the [MCP integration guide](https://fallow.tools/docs/integrations/mcp/).

Run `npx fallow setup agent install --dry-run` to preview the changes for each detected harness. Fallow supports Claude Code, Codex, Grok Build, OpenCode, Gemini CLI and GitHub Copilot.

Run `npx fallow setup agent install` to write the `AGENTS.md` guide, install both skills and register the MCP server. For a verified project-local install, Fallow uses `npx --no -- fallow-mcp`. Fallow also adds a gate for commits and pushes where the harness supports it.

The package also ships two version-matched agent skills: `skills/fallow` for analysis and `skills/fallow-setup` for setting up code-quality tooling. `fallow/capabilities.json` mirrors `fallow schema` for tools that need CLI and finding metadata without spawning the binary. TanStack Intent discovers the skills and the metadata from `node_modules`:

```bash
npx @tanstack/intent list
npx @tanstack/intent load fallow#fallow
npx @tanstack/intent load fallow#fallow-setup
```

## Framework support

Over 150 built-in framework plugins covering Next.js, Nuxt, Remix, Qwik, SvelteKit, Gatsby, Astro, Angular, NestJS, AdonisJS, Ember, Expo Router, Vite, Webpack, Vitest, Jest, Playwright, Cypress, Storybook, ESLint, TypeScript, Tailwind, UnoCSS, Prisma, Drizzle, Convex, Turborepo, Hardhat, and more. Entry points are auto-detected from `package.json`, so the first run needs no configuration.

## Configuration

Fallow starts without a config file. To customize the analysis, let [`fallow setup recommend`](https://fallow.tools/docs/cli/recommend/) propose a config from the detected stack, run `fallow init`, or create a config file in your project root.

`fallow setup recommend` is read-only. With `--format json`, it returns the full decision set for agents. It points TypeScript projects to the optional `--type-aware` pass without enabling it.

To create a config manually, use a file like this in your project root:

```jsonc
// .fallowrc.json
{
  "$schema": "./node_modules/fallow/schema.json",
  "entry": ["src/workers/*.ts", "scripts/*.ts"],
  "ignorePatterns": ["**/*.generated.ts"],
  "rules": {
    "unused-file": "error",
    "unused-export": "warn",
    "unused-type": "off"
  }
}
```

`$schema` gives editors autocomplete and validation and has no effect on analysis. The npm package ships a version-aligned schema at `./node_modules/fallow/schema.json`, so validation works offline with no editor trust prompt. TOML works too: `fallow init --toml` creates `fallow.toml`. Full reference: [configuration overview](https://fallow.tools/docs/configuration/overview/).

## Documentation

- [fallow.tools/docs](https://fallow.tools/docs/)
- [Fallow Cloud](https://fallow.cloud) (production runtime coverage and [CPU feedback for coding agents](https://fallow.tools/docs/cloud/agent-perf-loop/))
- [GitHub repository](https://github.com/fallow-rs/fallow)
- [Plugin authoring guide](https://github.com/fallow-rs/fallow/blob/main/docs/plugin-authoring.md)

## License

MIT
