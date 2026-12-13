# `dupes`: Duplication Detection

Finds code duplication and clones across the project.

By default, `fallow dupes` skips generated framework and tool output matching `**/.next/**`, `**/.nuxt/**`, `**/.svelte-kit/**`, `**/.turbo/**`, `**/.parcel-cache/**`, `**/.vite/**`, `**/.cache/**`, `**/out/**`, and `**/storybook-static/**`, and test and mock files matching `**/*.test.*`, `**/*.spec.*`, `**/__tests__/**`, and `**/__mocks__/**`. These defaults merge with `duplicates.ignore`. Set `duplicates.ignoreDefaults = false` to opt out and use only your configured ignore list. If the reported duplication percentage drops after upgrading, these default ignores are the expected reason.

## Flags

<!-- generated:flags:dupes:start -->
| Flag | Type | Default | Description |
|---|---|---|---|
| `--mode` | `strict\|mild\|weak\|semantic` | - | Detection mode: `strict`, `mild`, `weak`, or `semantic`. Defaults to the config file value, or `mild` if unset |
| `--near` | `bool` | `false` | Enable function-scoped near-miss clone detection |
| `--min-tokens` | `string` | - | Minimum token count for a clone group. Defaults to the config file value, or `50` if unset |
| `--min-lines` | `string` | - | Minimum line count for a clone group. Defaults to the config file value, or `5` if unset |
| `--min-occurrences` | `string` | - | Minimum number of instances before reporting a clone group. Raise this to skip pair-only clones and focus on wider duplication. Defaults to the config file value, or `2` if unset |
| `--skip-local` | `bool` | `false` | Report only the clone groups with instances in two or more directories |
| `--cross-language` | `bool` | `false` | Enable cross-language detection by stripping TypeScript type annotations to match TS and JS files |
| `--ignore-imports` | `bool` | `false` | Exclude imports, re-exports, and top-level static `require` bindings from clone detection (default). Pass `--no-ignore-imports` to include them |
| `--no-ignore-imports` | `bool` | `false` | Include imports, re-exports and top-level static `require` bindings in clone detection, overriding the default exclusion |
| `--ignore-symlinks` | `bool` | `false` | Exclude clone instances whose path is a symlink or inside a symlinked directory. Clone groups with fewer than two remaining instances are omitted; without this flag, JSON output marks them with `is_symlink: true` |
| `--no-ignore-symlinks` | `bool` | `false` | Include symlinked clone instances, overriding `duplicates.ignoreSymlinks: true` in the config file |
| `--top` | `string` | - | Show only the N highest-ranked clone groups, ranked by size, instance count, and spread. `clone_families[]` narrows to the remaining groups while `stats` still covers the full project (`clone_groups_shown` and `clone_groups_omitted` report the split). Rejected with exit code 2 alongside `--group-by`, which computes per-bucket stats over all clone groups |
| `--no-fragments` | `bool` | `false` | Omit verbatim source code from clone instances in `--format json` output. File paths and line and column ranges remain included, cutting payload size on large reports |
| `--trace` | `string` | - | Trace clone groups at a file location (`FILE:LINE`, such as `src/utils.ts:42`) or by handle (`dup:<fingerprint>`, such as `dup:f42424e8`). The trace of each group adds an extract-function suggestion and the estimated savings. A proposed function name is added when fallow can derive one. |
| `--threshold` | `string` | - | Fail if duplication exceeds this percentage. `0` disables the gate (use `--fail-on-issues` to fail on any clone group). Defaults to the config file value, or `0` if unset |

Common global flags for this command: [`--format`](global-flags.md), [`--quiet`](global-flags.md), [`--changed-since`](global-flags.md), [`--baseline`](global-flags.md), [`--save-baseline`](global-flags.md), [`--workspace`](global-flags.md), [`--changed-workspaces`](global-flags.md), [`--group-by`](global-flags.md), [`--explain-skipped`](global-flags.md).
<!-- generated:flags:dupes:end -->

With `--group-by`, each clone group goes to its **largest owner** (the most instances; an alphabetical tiebreak): a group split 2 `src` / 1 `lib` appears under `src`. JSON adds `grouped_by` plus a `groups` array. Each bucket carries dedup-aware `stats`, `clone_groups` (each group has `primary_owner` and a per-instance `owner`), and `clone_families`. SARIF results carry `properties.group`, and CodeClimate issues carry a top-level `group` field. Compact and markdown output fall back to ungrouped output with a stderr note.

## Detection Modes

| Mode | Behavior |
|------|----------|
| `strict` | Exact token match (no normalization) |
| `mild` | Syntax normalized (whitespace, semicolons) |
| `weak` | Different literal values treated as equivalent |
| `semantic` | Renamed variables also treated as equivalent |

Near-miss detection is an independent opt-in, not another normalization mode.
Near groups include `similarity`; every clone-group finding includes `spread`.

## Test Clone Groups

Each clone group has a `location`: `source` (no instance in a test file), `test` (every instance in a test file), or `mixed`. A test file matches a `duplicates.tests.patterns` glob or a built-in pattern: `**/*.test.*`, `**/*.spec.*`, `**/*.e2e.*`, `**/*.e2e-spec.*`, `**/*.bench.*`, `**/*.fixture.*`, `**/*.stories.*`, `**/*.story.*`, `**/__tests__/**`, `**/__mocks__/**`, `**/__snapshots__/**`, `**/__fixtures__/**`, `**/test-d/**`, `**/test/**` or `**/tests/**`. The default ignores remove `*.test.*`, `*.spec.*`, `__tests__` and `__mocks__` files before detection, so with `ignoreDefaults: true` a `test` group comes from the other patterns. The test-runner plugins do not add test patterns: add a project-specific name such as `*.test-prop.ts` to `duplicates.tests.patterns`. JSON shows `location` on each group, SARIF on `properties.location`, compact output adds `location=test` or `location=mixed`, and human and markdown output label `test` and `mixed` groups.

`duplicates.tests.minTokens` and `duplicates.tests.minLines` set a larger minimum size for `test` groups only. Without them, `test` groups use `minTokens` and `minLines`. A `test` group below the minimum is not reported and does not count in the stats; `stats.clone_groups_below_test_minimum` gives the number of hidden groups.

```json
{ "duplicates": { "tests": { "patterns": ["src/**/*.test-prop.ts"], "minTokens": 120 } } }
```

## Examples

```bash
# Default duplication scan
fallow dupes --format json --quiet

# Semantic mode (detects renames)
fallow dupes --format json --quiet --mode semantic

# Cross-directory only, fail at 5%
fallow dupes --format json --quiet --skip-local --threshold 5

# Trace clones at a specific location
fallow dupes --format json --quiet --trace src/utils.ts:42

# Deep-dive a clone group by its dup:<id> fingerprint (from the listing or JSON)
fallow dupes --format json --quiet --trace dup:7f3a2c1e

# Only check duplication in changed files
fallow dupes --format json --quiet --changed-since main

# Incremental CI
fallow dupes --format json --quiet --save-baseline fallow-baselines/dupes.json
fallow dupes --format json --quiet --baseline fallow-baselines/dupes.json --threshold 5
```
