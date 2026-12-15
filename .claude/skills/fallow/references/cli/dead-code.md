# `dead-code`: Dead Code Analysis

Run `fallow dead-code` for unused files, exports, dependencies, types and members. Run [`fallow architecture`](architecture.md) for cycles, boundaries and rule packs. Use bare `fallow` to check both sets of rules, duplication and health.

## Flags

<!-- generated:flags:dead-code:start -->
| Flag | Type | Default | Description |
|---|---|---|---|
| `--only-rules` | `string` | - | Report only these rules or groups (comma-separated, repeatable). An empty list reports nothing. Use a report rule code or a group. Valid names: unused-deps, misplaced-deps, suppressions, unused-file, unused-export, unused-type, private-type-leak, deprecated-export-in-use, unused-dependency, unused-dev-dependency, unused-optional-dependency, unused-enum-member, unused-class-member, unused-protected-class-member, namespace-escape, test-only-export, low-signal-test, unused-namespace-member, unused-store-member, unresolved-import, unlisted-dependency, unlisted-binary, duplicate-export, duplicate-export-alias, type-only-dependency, test-only-dependency, dev-dependency-in-production, invalid-client-export, mixed-client-server-barrel, misplaced-directive, unprovided-inject, unrendered-component, unused-component-prop, absent-component-prop, constant-parameter, unused-component-emit, unused-component-input, unused-component-output, unused-svelte-event, unused-server-action, unused-load-data-key, unused-effect-layer, unused-tagged-error, unproduced-catch-tag, route-collision, dynamic-segment-name-conflict, stale-suppression, missing-suppression-reason, unused-catalog-entry, empty-catalog-group, unresolved-catalog-reference, unused-dependency-override, misconfigured-dependency-override, prop-drilling, thin-wrapper, duplicate-prop-shape. |
| `--skip-rules` | `string` | - | Exclude these rules or groups (comma-separated, repeatable). Use a report rule code or a group. Valid names: unused-deps, misplaced-deps, suppressions, unused-file, unused-export, unused-type, private-type-leak, deprecated-export-in-use, unused-dependency, unused-dev-dependency, unused-optional-dependency, unused-enum-member, unused-class-member, unused-protected-class-member, namespace-escape, test-only-export, low-signal-test, unused-namespace-member, unused-store-member, unresolved-import, unlisted-dependency, unlisted-binary, duplicate-export, duplicate-export-alias, type-only-dependency, test-only-dependency, dev-dependency-in-production, invalid-client-export, mixed-client-server-barrel, misplaced-directive, unprovided-inject, unrendered-component, unused-component-prop, absent-component-prop, constant-parameter, unused-component-emit, unused-component-input, unused-component-output, unused-svelte-event, unused-server-action, unused-load-data-key, unused-effect-layer, unused-tagged-error, unproduced-catch-tag, route-collision, dynamic-segment-name-conflict, stale-suppression, missing-suppression-reason, unused-catalog-entry, empty-catalog-group, unresolved-catalog-reference, unused-dependency-override, misconfigured-dependency-override, prop-drilling, thin-wrapper, duplicate-prop-shape. |
| `--unused-files` | `bool` | `false` | Only report unused files |
| `--unused-exports` | `bool` | `false` | Only report unused exports |
| `--unused-deps` | `bool` | `false` | Report unused production, development and optional dependencies. Use --only-rules unused-deps,misplaced-deps for the v3 selection |
| `--misplaced-deps` | `bool` | `false` | Report type-only and test-only dependencies and devDependencies used in production |
| `--unused-types` | `bool` | `false` | Only report unused type exports |
| `--private-type-leaks` | `bool` | `false` | Only report private type leak findings (enables this opt-in rule) |
| `--deprecated-exports-in-use` | `bool` | `false` | Only report `@deprecated` exports that are still in use |
| `--unused-enum-members` | `bool` | `false` | Only report unused enum members |
| `--unused-class-members` | `bool` | `false` | Only report unused class members |
| `--unused-store-members` | `bool` | `false` | Only report unused store members |
| `--unused-namespace-members` | `bool` | `false` | Only report unused namespace members |
| `--unused-protected-class-members` | `bool` | `false` | Only report unused protected class members |
| `--namespace-escapes` | `bool` | `false` | Only report namespace imports used as a whole value (enables this opt-in rule) |
| `--test-only-exports` | `bool` | `false` | Only report exports used only by test files (enables this opt-in rule) |
| `--low-signal-tests` | `bool` | `false` | Only report low-signal tests (enables this opt-in rule) |
| `--unprovided-injects` | `bool` | `false` | Only report unprovided injects |
| `--unrendered-components` | `bool` | `false` | Only report unrendered components |
| `--unused-component-props` | `bool` | `false` | Only report unused component props |
| `--absent-component-props` | `bool` | `false` | Only report optional props omitted by all reachable callers (enables this opt-in rule) |
| `--constant-parameters` | `bool` | `false` | Only report parameters that receive the same value at every visible call site (enables this opt-in rule) |
| `--unused-component-emits` | `bool` | `false` | Only report unused component emits |
| `--unused-component-inputs` | `bool` | `false` | Only report unused component inputs |
| `--unused-component-outputs` | `bool` | `false` | Only report unused component outputs |
| `--unused-svelte-events` | `bool` | `false` | Only report unused Svelte dispatched events |
| `--unused-effect-layers` | `bool` | `false` | Only report Effect layers composed only into unused layers |
| `--unused-tagged-errors` | `bool` | `false` | Only report Effect tagged errors that no code creates |
| `--unproduced-catch-tags` | `bool` | `false` | Only report `catchTag` handlers for tags that no code creates |
| `--unused-server-actions` | `bool` | `false` | Only report unused server actions |
| `--unused-load-data-keys` | `bool` | `false` | Only report unused route load and loader data keys |
| `--unresolved-imports` | `bool` | `false` | Only report unresolved imports |
| `--unlisted-deps` | `bool` | `false` | Only report unlisted dependencies |
| `--unlisted-binaries` | `bool` | `false` | Only report binaries not provided by any installed package |
| `--duplicate-exports` | `bool` | `false` | Only report duplicate exports |
| `--duplicate-export-aliases` | `bool` | `false` | Only report bindings exported under two or more names from the same file |
| `--stale-suppressions` | `bool` | `false` | Only report stale suppression comments |
| `--unused-catalog-entries` | `bool` | `false` | Only report unused pnpm or Bun catalog entries |
| `--empty-catalog-groups` | `bool` | `false` | Only report empty pnpm or Bun catalog groups |
| `--unresolved-catalog-references` | `bool` | `false` | Only report unresolved pnpm or Bun catalog references |
| `--unused-dependency-overrides` | `bool` | `false` | Only report unused package-manager dependency overrides |
| `--misconfigured-dependency-overrides` | `bool` | `false` | Only report misconfigured package-manager dependency overrides |
| `--include-duplication` | `bool` | `false` | Also run duplication analysis and cross-reference clone groups with dead code |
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
## Rule lists

Pass one or more codes from the table to `--only-rules` or `--skip-rules`. Separate them with commas or repeat the option. The groups are `unused-deps`, `misplaced-deps` and `suppressions`.

Use `--only-rules unused-deps,misplaced-deps` for the v3 selection. With `--only-rules unused-deps`, JSON includes `misplaced_dependencies_hidden`. This counts enabled placement findings in scope before baselines and finding ID selection. The count can be zero. It does not contribute to `total_findings`. If a regression baseline includes placement findings, use both groups or save a new baseline for unused packages alone.

<!-- generated:flags:dead-code-filters:start -->
| Rule | Description |
|---|---|
| `unused-file` | File is not reachable from any entry point |
| `unused-export` | Export is never imported |
| `unused-type` | Type export is never imported |
| `private-type-leak` | Exported signature references a private type |
| `deprecated-export-in-use` | Export marked @deprecated is still referenced |
| `unused-dependency` | Dependency listed but never imported |
| `unused-dev-dependency` | Dev dependency listed but never imported |
| `unused-optional-dependency` | Optional dependency listed but never imported |
| `type-only-dependency` | Production dependency only used via type-only imports |
| `test-only-dependency` | Production dependency only imported by test files |
| `dev-dependency-in-production` | devDependency imported by production code with a runtime import |
| `unused-enum-member` | Enum member is never referenced |
| `unused-class-member` | Class member is never referenced |
| `unused-store-member` | Store member is never accessed by any consumer |
| `unused-protected-class-member` | Protected class member is never referenced |
| `namespace-escape` | Namespace binding is used as a whole value, so its exports are not checked |
| `test-only-export` | Export is used only by test-side files |
| `low-signal-test` | Test provides weak or noisy verification signal |
| `unused-namespace-member` | Namespace member is never referenced |
| `unresolved-import` | Import could not be resolved |
| `unlisted-dependency` | Dependency used but not in package.json |
| `unlisted-binary` | Binary used but provided by no installed package |
| `duplicate-export` | Export name appears in multiple modules |
| `duplicate-export-alias` | One module exports one binding under two or more names |
| `stale-suppression` | Suppression comment or tag no longer matches any finding |
| `missing-suppression-reason` | Suppression comment omits a required reason |
| `unused-catalog-entry` | Catalog entry not referenced by any workspace package |
| `empty-catalog-group` | Named catalog group has no entries |
| `unresolved-catalog-reference` | package.json references a catalog that does not declare the package |
| `unused-dependency-override` | Package-manager override target is not declared or resolved |
| `misconfigured-dependency-override` | Package-manager override has an unparsable key or value |
| `invalid-client-export` | "use client" file exports a server-only / route-config name |
| `mixed-client-server-barrel` | Barrel re-exports both a "use client" module and a server-only module |
| `misplaced-directive` | "use client" / "use server" directive is not in the leading position and is ignored |
| `unprovided-inject` | inject() / getContext() reads a key that no provide() / setContext() supplies |
| `unrendered-component` | A component is reachable through a barrel but rendered nowhere |
| `absent-component-prop` | Known reachable callers omit an optional prop consumed inside its component |
| `constant-parameter` | Each visible call passes a function parameter in the same way |
| `unused-component-prop` | A Vue, Svelte, or React component prop is referenced nowhere in its own component |
| `unused-component-emit` | A Vue <script setup> defineEmits event is emitted nowhere in its own component |
| `unused-component-input` | An Angular @Input() / signal input() / model() input is read nowhere in its own component |
| `unused-component-output` | An Angular @Output() / signal output() output is emitted nowhere in its own component |
| `unused-svelte-event` | A Svelte component dispatches a createEventDispatcher event whose name is listened to nowhere in the project |
| `unused-effect-layer` | An Effect layer is composed only into layers that nothing uses |
| `unused-tagged-error` | An Effect tagged error class is referenced only as a type or a catchTag string, and no code constructs or fails with it |
| `unproduced-catch-tag` | A catchTag handler names a project error tag that no code produces |
| `unused-server-action` | A Next.js Server Action exported from a "use server" file is referenced by no code in the project |
| `unused-load-data-key` | A SvelteKit load() or React Router / Remix loader return-object key is read by no consumer |
| `prop-drilling` | A React/Preact prop is forwarded unchanged through 2 or more components to a distant consumer |
| `thin-wrapper` | A React/Preact component whose whole body is a single spread-forwarded child render (a candidate for inlining) |
| `duplicate-prop-shape` | Three or more React/Preact components across two or more files declare an identical prop-name set (a missing shared Props type) |
| `route-collision` | Two or more Next.js App Router route files resolve to the same URL |
| `dynamic-segment-name-conflict` | Sibling Next.js dynamic route segments use different slug names at the same position |
<!-- generated:flags:dead-code-filters:end -->

`--only-rules deprecated-export-in-use` selects deprecated exports that still have consumers. The rule defaults to `warn`. Each finding has the exact `consumer_count` and a sample of up to 10 consumers. `fallow dead-code --trace FILE:EXPORT` lists all of them.

Unused class members default to `warn`. If `--type-aware` confirms that a member has no static references and reachability evidence is complete, the default for that member is `error`. Set `unused-class-member` in [`rules`](configuration.md) to choose a fixed severity.

Each `--only-rules low-signal-test` finding has the `test_id` of its test in the format of `fallow mutation` (`<file>::<suite> > <test>`, with ` (n)` for a repeated name), and `test_id_exact`. Use the ID as a `--kill-matrix-for` target. When `test_id_exact` is `false`, the ID is the source text of a formatted title (an `.each` placeholder or a template literal), or the finding covers more than one test (a `.each` test or a test in a `.each` suite), or a test in a loop, a branch or a helper can move the ` (n)` number: match it by hand. Both fields are absent when a title is not a literal. A `duplicate-table-case` finding also has `table_row`, the 1-based row that repeats an earlier row. With more than one Vitest project, add the `<project>::` prefix that mutation uses.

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
fallow dead-code --format json --quiet --only-rules unused-export

# PR check: only changed files
fallow dead-code --format json --quiet --changed-since main --fail-on-findings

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
fallow dead-code --format json --quiet --baseline fallow-baselines/dead-code.json --fail-on-findings

# Save regression counts in a separate file
fallow dead-code --format json --quiet --save-regression-baseline counts.json
# Then compare on PRs
fallow dead-code --format json --quiet --regression-baseline counts.json --fail-on-regression --tolerance 2%

# Scope to specific files (e.g., lint-staged)
fallow dead-code --format json --quiet --file src/utils.ts --file src/helpers.ts

# Catch typos in entry file exports
fallow dead-code --format json --quiet --include-entry-exports
```
