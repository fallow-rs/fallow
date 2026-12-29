# `trace`: Symbol Call Chains

Walk the callers and callees of one exported symbol through the module graph. Callers are the modules that import the symbol (walked up); callees are the symbol's module's import-symbol edges plus its intra-module call sites (walked down). Best-effort and syntactic per ADR-001: resolved and unresolved callees are reported honestly, never silently dropped. This is its own surface, never folded into the ranked review brief.

The target is a positional argument, formatted as `FILE:SYMBOL` (for example `src/utils.ts:formatDate`). When neither `--callers` nor `--callees` is given, both directions are walked.

```bash
fallow trace src/utils.ts:formatDate
fallow trace src/utils.ts:formatDate --callers --depth 3
fallow trace src/utils.ts:formatDate --callees --limit 10
fallow trace --path src/main.ts src/chart.ts --format json --quiet
fallow trace --path src/main.ts src/chart.ts --eager-only --format json --quiet
```

The default trace shows the first 50 resolved callee hops, with direct imports first.
If JSON includes `callees_omitted`, add that count to the length of `callees` for the total.
Use `--limit 0` for the complete list. The limit leaves callers and unresolved calls intact.

Each `--path` hop carries `type_only` and `dynamic`. A `dynamic` hop loads its target only on demand (`import()`, a lazy glob) or on another thread (a worker, a fork). `--eager-only` follows static value imports only, so its route explains why a module is in the `--entry-weight` eager set of `fallow project info`.

<!-- generated:flags:trace:start -->
| Flag | Type | Default | Description |
|---|---|---|---|
| `--dependency` | `string` | - | Report how the codebase uses each imported name from a package: file and call counts, one hop through local wrappers, and unresolved uses. Use `--sites`, `--specifier`, `--limit`, and `--cursor` to page usage sites. Pass `--callers --depth N` to include files that import the callers. |
| `--specifier` | `string` | - | With `--dependency`, filter to these imported names (repeatable or comma-separated). Enables paged usage sites |
| `--sites` | `bool` | `false` | With `--dependency`, list usage sites with file, line, and column |
| `--limit` | `string` | - | Limit resolved callees to N hops (default 50, zero for all). With `--dependency`, request a page of 1 to 500 usage sites (default 50) |
| `--cursor` | `string` | - | With `--dependency`, pagination token from `next_cursor` of the previous page. Enables paged usage sites |
| `--path` | `string` | - | Find the shortest import path between two files (for example `--path src/app.ts src/db.ts`). Conflicts with the symbol target and call-chain flags |
| `--eager-only` | `bool` | `false` | With `--path`, follow only static value imports so the path shows why `TO` loads before `FROM` runs. Excludes `import()`, lazy globs, worker loads, and `import type` |
| `--callers` | `bool` | `false` | Walk callers (modules that import the symbol). If neither `--callers` nor `--callees` is set, walks both directions |
| `--callees` | `bool` | `false` | Walk callees (imported symbols and unresolved call sites). If neither `--callers` nor `--callees` is set, walks both directions |
| `--depth` | `string` | - | Maximum traversal depth in either direction (default: 2) |

Common global flags for this command: [`--format`](global-flags.md), [`--quiet`](global-flags.md), [`--root`](global-flags.md), [`--config`](global-flags.md).
<!-- generated:flags:trace:end -->

## Runtime errors

Use `fallow trace error [FILE|-]` to resolve stack frames to definitions. Pass `-` to read the trace from standard input.
