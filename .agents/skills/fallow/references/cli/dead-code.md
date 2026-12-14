# `dead-code`: Dead Code Analysis

Run `fallow dead-code` for unused files, exports, dependencies, types and members. Run [`fallow architecture`](architecture.md) for cycles, boundaries and rule packs. Use bare `fallow` to check both sets of rules, duplication and health.

## Flags

<!-- generated:flags:dead-code:start -->
| Flag | Type | Default | Description |
|---|---|---|---|
| `--include-dupes` | `bool` | `false` | Also run duplication analysis and cross-reference clone groups with dead code |
| `--trace` | `string` | - | Trace why an export is used or unused (format: `FILE:EXPORT_NAME`) |
| `--trace-file` | `string` | - | Trace all imports, exports, and importers for a file |
| `--trace-dependency` | `string` | - | Trace where a package dependency is used |
| `--impact-closure` | `string` | - | Compute the impact closure for a file: transitive affected files and coordination gaps along reverse dependencies and re-export chains. `fallow inspect` reports the same closure |
| `--symbol-impact` | `string` | - | Compute callers, affected files, and targeted tests for an exported symbol |
| `--file` | `string` | - | Only report findings in the specified files (repeatable). Fallow still builds the full project graph and filters only the reported findings. Useful for lint-staged pre-commit hooks |
| `--finding-id` | `string` | - | Only report findings matching these `finding_id` values (repeatable or comma-separated). IDs remain stable across filters. JSON output adds `finding_id_query`, where a missing ID means resolved only if `conclusive` is true |
| `--top` | `string` | - | Show only the top N findings per category in human output. JSON, SARIF, and CodeClimate outputs always include every finding because they control exit codes and CI baselines |

Common global flags for this command: [`--format`](global-flags.md), [`--quiet`](global-flags.md), [`--output-file`](global-flags.md), [`--changed-since`](global-flags.md), [`--max-file-size`](global-flags.md), [`--production`](global-flags.md), [`--no-production`](global-flags.md), [`--production-dead-code`](global-flags.md), [`--baseline`](global-flags.md), [`--save-baseline`](global-flags.md), [`--workspace`](global-flags.md), [`--changed-workspaces`](global-flags.md), [`--include-entry-exports`](global-flags.md).
<!-- generated:flags:dead-code:end -->
## Issue Type Filters

Use `--unused-deps --misplaced-deps` for the v3 selection. With `--unused-deps` and no `--misplaced-deps`, JSON includes `misplaced_dependencies_hidden`. This counts enabled placement findings in scope before baselines and finding ID selection. The count can be zero. It does not contribute to `total_issues`. If a regression baseline includes placement findings, use both flags or save a new baseline for unused packages alone.

<!-- generated:flags:dead-code-filters:start -->
| Flag | Issue Type |
|---|---|
| `--unused-files` | Unused files |
| `--unused-exports` | Unused exports |
| `--unused-deps` | Unused packages in `dependencies`, `devDependencies` and `optionalDependencies` |
| `--misplaced-deps` | Type-only and test-only dependencies and dev dependencies used in production |
| `--unused-types` | Unused types |
| `--private-type-leaks` | Opt-in API hygiene check (default `off`) for exported signatures that reference same-file private types. Storybook `*.stories.*` story files and framework routing convention files (Next.js App + Pages Router, Gatsby, Remix v2, TanStack Router, Expo Router) are skipped to avoid noise. Enable via this flag or `private-type-leaks: "warn"` / `"error"` in [`rules`](configuration.md). |
| `--deprecated-exports-in-use` | Export marked @deprecated is still referenced |
| `--unused-enum-members` | Unused enum members |
| `--unused-class-members` | Unused class members |
| `--unused-store-members` | Unused Pinia store members |
| `--unused-namespace-members` | Namespace member is never referenced |
| `--unused-protected-class-members` | Protected class member is never referenced |
| `--namespace-escapes` | Namespace binding is used as a whole value, so its exports are not checked |
| `--test-only-exports` | Export is used only by test-side files |
| `--low-signal-tests` | Test provides weak or noisy verification signal |
| `--unprovided-injects` | inject() / getContext() reads a key that no provide() / setContext() supplies |
| `--unrendered-components` | A Vue / Svelte component is reachable through a barrel but rendered nowhere |
| `--unused-component-props` | A Vue defineProps prop or React component prop is referenced nowhere in its own component |
| `--absent-component-props` | Known reachable callers omit an optional prop consumed inside its component |
| `--constant-parameters` | Each visible call passes a function parameter in the same way |
| `--unused-component-emits` | A Vue <script setup> defineEmits event is emitted nowhere in its own component |
| `--unused-component-inputs` | An Angular @Input() / signal input() / model() is read nowhere in its own component (class body or template); needs `@angular/core` dep |
| `--unused-component-outputs` | An Angular @Output() / signal output() is emitted (.emit()) nowhere in its own component; needs `@angular/core` dep |
| `--unused-svelte-events` | A Svelte createEventDispatcher event is listened to nowhere in the project |
| `--unused-effect-layers` | An Effect layer is composed only into layers that nothing uses |
| `--unused-tagged-errors` | An Effect tagged error class is referenced only as a type or a catchTag string, and no code constructs or fails with it |
| `--unproduced-catch-tags` | A catchTag handler names a project error tag that no code produces |
| `--unused-server-actions` | A Next.js Server Action exported from a "use server" file is referenced by no code in the project |
| `--unused-load-data-keys` | A SvelteKit load() or React Router / Remix loader return-object key is read by no consumer |
| `--unresolved-imports` | Unresolved imports |
| `--unlisted-deps` | Unlisted dependencies |
| `--unlisted-binaries` | Binary used but provided by no installed package |
| `--duplicate-exports` | Duplicate exports |
| `--duplicate-export-aliases` | One module exports one binding under two or more names |
| `--stale-suppressions` | Stale suppression comments or `@expected-unused` JSDoc tags |
| `--unused-catalog-entries` | Unused pnpm catalog entries |
| `--empty-catalog-groups` | Empty named pnpm catalog groups |
| `--unresolved-catalog-references` | Package references to missing pnpm catalog entries |
| `--unused-dependency-overrides` | Unused package-manager dependency overrides |
| `--misconfigured-dependency-overrides` | Misconfigured package-manager dependency overrides |
<!-- generated:flags:dead-code-filters:end -->

`--deprecated-exports-in-use` selects deprecated exports that still have consumers. The rule defaults to `warn`. Each finding has the exact `consumer_count` and a sample of up to 10 consumers. `fallow dead-code --trace FILE:EXPORT` lists all of them.

Unused class members default to `warn`. If `--type-aware` confirms that a member has no static references and reachability evidence is complete, the default for that member is `error`. Set `unused-class-members` in [`rules`](configuration.md) to choose a fixed severity.

Each `--low-signal-tests` finding has the `test_id` of its test in the format of `fallow mutation` (`<file>::<suite> > <test>`, with ` (n)` for a repeated name), and `test_id_exact`. Use the ID as a `--kill-matrix-for` target. When `test_id_exact` is `false`, the ID is the source text of a formatted title (an `.each` placeholder or a template literal), or the finding covers more than one test (a `.each` test or a test in a `.each` suite), or a test in a loop, a branch or a helper can move the ` (n)` number: match it by hand. Both fields are absent when a title is not a literal. A `duplicate-table-case` finding also has `table_row`, the 1-based row that repeats an earlier row. With more than one Vitest project, add the `<project>::` prefix that mutation uses.

Each consumer in `--trace FILE:EXPORT` and each coordination gap in `--impact-closure` has `search_visibility` (`found`, `renamed`, `missed`). A `grep -w` for the export name does not find a `missed` consumer. When `search_as` is present, search for that name in that consumer file. A coordination gap with more than one consumed symbol names the symbol of these fields in `search_symbol`.

## Production mode

`--production` (or `production: true`, or `production: { deadCode: true }` in the config) drops each file that matches a built-in production pattern before analysis. The patterns are fixed:

- test and spec files: `**/*.test.*`, `**/*.spec.*`, `**/*.e2e.*`, `**/*.e2e-spec.*`, `**/*.bench.*`, `**/*.fixture.*`;
- stories: `**/*.stories.*`, `**/*.story.*`;
- test directories: `**/__tests__/**`, `**/__mocks__/**`, `**/__snapshots__/**`, `**/__fixtures__/**`, `**/test-d/**`, `**/test/**`, `**/tests/**`;
- tooling config at the project root: `*.config.*`;
- dotfiles: `**/.*.js`, `**/.*.ts`, `**/.*.mjs`, `**/.*.cjs`.

A directory pattern also matches production source in a directory with that name, for example `src/components/runner/test/Runner.vue`. Fallow then does not analyze the file, so an export or a parameter that only this file uses can appear in a finding. When a production file imports such a file, `workspace_diagnostics[]` carries one `production-excluded-file-imported` entry for each pattern. The entry has `pattern`, `file_count`, and `files` (the first five files). The human output prints the same warning on stderr.

`ignorePatterns` cannot bring a file back that a production pattern drops. To analyze the file, move it out of the matched path (for example, rename the `test` directory), or run that analysis without production mode: `--no-production`, or `production: { deadCode: false }` in the config.

## Examples

```bash
# Full analysis with JSON output
fallow dead-code --format json --quiet

# Only unused exports
fallow dead-code --format json --quiet --unused-exports

# PR check: only changed files
fallow dead-code --format json --quiet --changed-since main --fail-on-issues

# CI mode with SARIF upload
fallow dead-code --ci

# Production-only analysis
fallow dead-code --format json --quiet --production

# Single workspace package
fallow dead-code --format json --quiet --workspace my-package

# Multiple workspaces: comma-separated
fallow dead-code --format json --quiet --workspace web,admin

# Glob (matches package name OR relative path)
fallow dead-code --format json --quiet --workspace 'apps/*'

# Exclude a workspace from the set
fallow dead-code --format json --quiet --workspace 'apps/*,!apps/legacy'

# Monorepo CI: auto-scope to workspaces containing any file changed since origin/main
fallow dead-code --format json --quiet --changed-workspaces origin/main

# Debug: trace an export
fallow dead-code --format json --quiet --trace src/utils.ts:myFunction

# Incremental adoption with baseline
fallow dead-code --format json --quiet --save-baseline fallow-baselines/dead-code.json
fallow dead-code --format json --quiet --baseline fallow-baselines/dead-code.json --fail-on-issues

# Save regression counts in a separate file
fallow dead-code --format json --quiet --save-regression-baseline counts.json
# Then compare on PRs
fallow dead-code --format json --quiet --regression-baseline counts.json --fail-on-regression --tolerance 2%

# Scope to specific files (e.g., lint-staged)
fallow dead-code --format json --quiet --file src/utils.ts --file src/helpers.ts

# Catch typos in entry file exports
fallow dead-code --format json --quiet --include-entry-exports
```
