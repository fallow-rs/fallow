# `duplication`: Duplication Detection

Finds code duplication and clones across the project.

By default, `fallow duplication` excludes two independent groups of files before clone detection:

- Generated framework and tool output (`**/.next/**`, `**/.nuxt/**`, `**/.svelte-kit/**`, `**/.turbo/**`, `**/.parcel-cache/**`, `**/.vite/**`, `**/.cache/**`, `**/out/**`, and `**/storybook-static/**`). These defaults merge with `duplication.ignore`. Set `duplication.ignoreDefaults = false` to disable only these generated-output ignores.
- Detected test files (`**/*.test.*`, `**/*.spec.*`, `**/__tests__/**`, `**/test/**`, `**/tests/**`, `**/__mocks__/**`, and patterns in `duplication.tests.patterns`), even when `duplication.ignoreDefaults` is `false`. Set `duplication.tests.ignore = false` to analyze test files.

## Flags

<!-- generated:flags:duplication:start -->
| Flag | Type | Default | Description |
|---|---|---|---|
| `--only-rules` | `string` | - | Report only these rules or groups (comma-separated, repeatable). An empty list reports nothing. Use a report rule code or a group. Valid names: suppressions, code-duplication, stale-suppression, invalid-suppression-marker. |
| `--skip-rules` | `string` | - | Exclude these rules or groups (comma-separated, repeatable). Use a report rule code or a group. Valid names: suppressions, code-duplication, stale-suppression, invalid-suppression-marker. |
| `--mode` | `exact\|structural\|loose` | - | Match exact tokens (default), local renames (structural) or all names and literals (loose) |
| `--near` | `bool` | `false` | Enable function-scoped near-miss clone detection |
| `--min-tokens` | `string` | - | Minimum token count for a clone group, 1 or more. Defaults to the config file value, or `50` if unset |
| `--min-lines` | `string` | - | Minimum line count for a clone group. Defaults to the config file value, or `5` if unset |
| `--min-occurrences` | `string` | - | Minimum number of instances before reporting a clone group. Raise this to skip pair-only clones and focus on wider duplication. Defaults to the config file value, or `2` if unset |
| `--skip-local` | `bool` | `false` | Report only the clone groups with instances in two or more directories |
| `--cross-language` | `bool` | `false` | Enable cross-language detection by stripping TypeScript type annotations to match TS and JS files |
| `--ignore-imports` | `bool` | `false` | Exclude imports, re-exports, and top-level static `require` bindings from clone detection (default). Pass `--no-ignore-imports` to include them |
| `--no-ignore-imports` | `bool` | `false` | Include imports, re-exports and top-level static `require` bindings in clone detection, overriding the default exclusion |
| `--ignore-symlinks` | `bool` | `false` | Exclude files and directories reached through symlinks (default). Use --no-ignore-symlinks to include them with is_symlink set to true |
| `--no-ignore-symlinks` | `bool` | `false` | Include symlinked clone instances, overriding `duplication.ignoreSymlinks: true` in the config file |
| `--test-profile` | `standard\|report-only` | - | Reporting and gating profile for test-only clone groups (`standard` or `report-only`). Use `report-only` to report test-harness clones in a non-gating `test_harness_profile` section without affecting production thresholds or failure gates |
| `--top` | `string` | - | Show only the N highest-ranked clone groups, ranked by size, instance count, and spread. `clone_families[]` narrows to the remaining groups while `stats` still covers the full project (`clone_groups_shown` and `clone_groups_omitted` report the split). Rejected with exit code 2 alongside `--group-by`, which computes per-bucket stats over all clone groups |
| `--no-fragments` | `bool` | `false` | Omit verbatim source code from clone instances in `--format json` output. File paths and line and column ranges remain included, cutting payload size on large reports |
| `--trace` | `string` | - | Trace clone groups at a file location (`FILE:LINE`, such as `src/utils.ts:42`) or by handle (`dup:<fingerprint>`, such as `dup:ebed5872f42424e8`). The trace of each group adds an extract-function suggestion and the estimated savings. A proposed function name is added when fallow can derive one. |
| `--threshold` | `string` | - | Fail if duplication exceeds this percentage. Zero permits no duplication. The gate is off when neither the command nor the config sets a limit |

Common global flags for this command: [`--format`](global-flags.md), [`--quiet`](global-flags.md), [`--changed-since`](global-flags.md), [`--baseline`](global-flags.md), [`--save-baseline`](global-flags.md), [`--workspace`](global-flags.md), [`--changed-workspaces`](global-flags.md), [`--group-by`](global-flags.md), [`--explain-skipped`](global-flags.md).
<!-- generated:flags:duplication:end -->

With `--group-by`, each clone group goes to its **largest owner** (the most instances; an alphabetical tiebreak): a group split 2 `src` / 1 `lib` appears under `src`. JSON adds `grouped_by` plus a `groups` array. Each bucket carries `key`, dedup-aware `stats`, `findings`, and `clone_families`. Each finding has `details.primary_owner` and an `owner` in each entry of `details.instances[]`. SARIF results carry `properties.group`, and CodeClimate findings carry a top-level `group` field. Compact and markdown output fall back to ungrouped output with a stderr note.

## Detection Modes

| Mode | Behavior |
|------|----------|
| `exact` | Match AST tokens, including identifiers and literals (default) |
| `structural` | Allow consistent local renames and strip annotations inside functions with bodies. Also reports each copy that `exact` reports |
| `loose` | Normalize all names and literal values |

V4 rejects the v3 mode names `strict`, `mild`, `weak`, and `semantic` with exact replacements (`exact`, `exact` with `ignoreStringValues: true`, and `loose` with `consistentIdentifiers: false` to keep v3 matches). Run `fallow migrate v4 --write` to upgrade v3 configs.

Use `--near` for advisory Type-3 matches. Read `near_clone_groups` for their `similarity`. Only `code-duplication` findings count toward duplication statistics and gates. Omit the threshold to disable it. Zero permits no duplication.

Fallow ignores symlinks by default. Use `--no-ignore-symlinks` to include linked files. The JSON marks them with `is_symlink: true`.

## Test Clone Groups

Test files are excluded before detection by default (`duplication.tests.ignore: true`). A test file matches a `duplication.tests.patterns` glob or a built-in pattern: `**/*.test.*`, `**/*.spec.*`, `**/*.e2e.*`, `**/*.e2e-spec.*`, `**/*.bench.*`, `**/*.fixture.*`, `**/*.stories.*`, `**/*.story.*`, `**/__tests__/**`, `**/__mocks__/**`, `**/__snapshots__/**`, `**/__fixtures__/**`, `**/test-d/**`, `**/test/**` or `**/tests/**`. Set `duplication.tests.ignore` to `false` to analyze test files. When test files are included, each clone group has a `location`: `source` (no instance in a test file), `test` (every instance in a test file), or `mixed`. The test-runner plugins do not add test patterns: add a project-specific name such as `*.test-prop.ts` to `duplication.tests.patterns`. JSON shows `location` on each group, SARIF on `properties.location`, compact output adds `location=test` or `location=mixed`, and human and markdown output label `test` and `mixed` groups.

`duplication.tests.minTokens` and `duplication.tests.minLines` set a larger minimum size for `test` groups only (when `duplication.tests.ignore` is `false`). Without them, `test` groups use `minTokens` and `minLines`. A `test` group below the minimum is not reported and does not count in the stats; `stats.clone_groups_below_test_minimum` gives the number of hidden groups.

```json
{ "duplication": { "tests": { "ignore": false, "patterns": ["src/**/*.test-prop.ts"], "minTokens": 120 } } }
```

## Examples

```bash
# Default duplication scan
fallow duplication --format json --quiet

# Structural mode (detects local renames)
fallow duplication --format json --quiet --mode structural

# Cross-directory only, fail at 5%
fallow duplication --format json --quiet --skip-local --threshold 5

# Trace clones at a specific location
fallow duplication --format json --quiet --trace src/utils.ts:42

# Deep-dive a clone group by its dup:<id> fingerprint (from the listing or JSON)
fallow duplication --format json --quiet --trace dup:cf7811ac7f3a2c1e

# Only check duplication in changed files
fallow duplication --format json --quiet --changed-since main

# Incremental CI
fallow duplication --format json --quiet --save-baseline fallow-baselines/duplication.json --threshold 5
fallow duplication --format json --quiet --baseline fallow-baselines/duplication.json --threshold 5
```
