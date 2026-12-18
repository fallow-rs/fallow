# Global Flags

Available on all commands:

<!-- generated:flags:global:start -->
| Flag | Type | Default | Description |
|---|---|---|---|
| `path` | `string` | - | Limit reported findings to this file or directory (default: whole project). Fallow still builds the full project graph and narrows only the reported findings |
| `-r, --root` | `string` | - | Project root directory |
| `-c, --config` | `string` | - | Path to a config file (`.fallowrc.json`, `.fallowrc.jsonc`, `fallow.toml`, or `.fallow.toml`) |
| `--allow-remote-extends` | `bool` | `false` | Allow trusted config files to extend HTTPS URLs |
| `-f, --format` | `human\|json\|sarif\|compact\|markdown\|codeclimate\|pr-comment-github\|pr-comment-gitlab\|review-github\|review-gitlab\|badge\|github-annotations\|github-summary` | `human` | Output format (alias: `--output`) |
| `--pretty` | `bool` | `false` | Indent JSON output for readability. Requires JSON output |
| `--lean` | `bool` | `false` | Compact JSON output for dead-code, health, and combined reports by omitting empty arrays and zero summary counts, grouping workspace diagnostics, capping health tables, and moving repeated action text to `_meta.actions`. Exits with code 2 on unsupported commands or non-JSON output. Run without `--lean` for the full diagnostic list and uncapped tables. |
| `--full-tables` | `bool` | `false` | With `--lean`, keep all rows in health tables (`hotspots`, `file_scores`, `large_functions`) |
| `-q, --quiet` | `bool` | `false` | Suppress progress output. On `audit`, print only actionable findings |
| `--changed-since` | `string` | - | Scope the findings to the files changed since this git ref (for example `main` or `HEAD~5`). Project-level dependency findings and clone groups with one changed instance stay in the report. With the default `new-only` gate, `fallow audit` also keeps an unused file or export that the change made unused. Replaces any per-package refs configured under `workspaces.changedSince` for this run. On `fallow list --entry-weight`, compares the eager closure of each runtime entry with this ref instead. On `fallow list --affected-tests`, selects the tests for the files changed since this ref. |
| `--no-package-baselines` | `bool` | `false` | Ignore per-package refs in `workspaces.changedSince` for this run. Analyzes every workspace in full scope, such as when saving or gating a whole-project baseline. Global `--changed-since`, `--workspace`, and `--diff-file` scopes still apply. |
| `--diff-file` | `string` | - | Unified diff file for line-level scoping. Pass `-` to read from stdin. Project-level findings still appear. If both `--diff-file` and `--changed-since` are set, the diff controls finding scope while `--changed-since` controls file discovery |
| `--diff-stdin` | `bool` | `false` | Read a unified diff from stdin. Equivalent to `--diff-file -` |
| `--churn-file` | `string` | - | Import change history from a `fallow-churn/v1` JSON file instead of `git log`. Enables hotspots, ownership, and refactoring targets in projects without Git (such as Arc, Mercurial, or Perforce), resolved relative to `--root`. Affects `health --hotspots`, `--ownership`, and `--targets` only; `audit`, `impact`, and `--changed-since` still require Git |
| `--max-file-size` | `string` | - | Skip source files larger than this size in megabytes (default: 5). Pass `0` for no limit. Prevents out-of-memory errors from multi-megabyte generated or vendored files. Declaration files (`.d.ts`) are always analyzed. Skipped files are reported and excluded from analysis. Also settable via `FALLOW_MAX_FILE_SIZE`. |
| `--baseline` | `string` | - | Compare findings against a saved baseline file. Supported by bare `fallow`, `dead-code`, `architecture`, `dupes`, and `health`; other subcommands reject it. In bare combined mode, this applies to dead-code findings only; use `--health-baseline` and `--dupes-baseline` for the other analyses |
| `--baseline-mode` | `count\|identity` | - | How `--baseline` matches health findings: `count` (per file and category, default) or `identity` (per function identity). `identity` mode requires a baseline saved with `--baseline-mode identity` (such a baseline can still be read in `count` mode). A function's identity is its file path and function name, so renaming or moving a baselined function reports it as new; re-save the baseline after that refactor. Functions with the same name in one file, or unnamed functions, share an identity and can mask each other. Defaults to `count` if omitted. Saving without this flag refuses to overwrite an identity baseline; pass `--baseline-mode count` explicitly to downgrade it. |
| `--parent-run` | `string` | - | Correlate this run with a previous opt-in telemetry run. Used only for opt-in telemetry follow-up measurement. Not treated as a path, repository, package, or user identifier. |
| `--save-baseline` | `string` | - | Save the current findings as a baseline file. Supported by bare `fallow`, `dead-code`, `architecture`, `dupes`, and `health`; other subcommands reject it. In bare combined mode, this saves the dead-code baseline only; save the others with `fallow health --save-baseline health-baseline.json` and `fallow dupes --save-baseline dupes-baseline.json`. The path must resolve inside the project root, its Git work tree, the CI workspace, or a temp directory |
| `--no-baseline` | `bool` | `false` | Ignore baseline files configured under `baselines` (and `audit.*Baseline` on `fallow audit`) for this run, reporting all findings. Cannot be combined with a baseline file flag. Unlike `--no-package-baselines`, this does not affect `workspaces.changedSince` refs |
| `--production` | `bool` | `false` | Enable production mode: exclude test, story, and dev files, keep only start and build scripts, and report type-only dependencies |
| `--no-production` | `bool` | `false` | Disable production mode for every analysis, overriding `production: true` in the config file and `FALLOW_PRODUCTION`. Conflicts with `--production` |
| `--production-dead-code` | `bool` | `false` | Run dead-code analysis in production mode during a bare combined run. `FALLOW_PRODUCTION_DEAD_CODE` sets the same mode and takes precedence over `FALLOW_PRODUCTION`. |
| `--production-health` | `bool` | `false` | Run health analysis in production mode during a bare combined run. `FALLOW_PRODUCTION_HEALTH` sets the same mode and takes precedence over `FALLOW_PRODUCTION`. |
| `--production-dupes` | `bool` | `false` | Run duplication analysis in production mode during a bare combined run. `FALLOW_PRODUCTION_DUPES` sets the same mode and takes precedence over `FALLOW_PRODUCTION`. |
| `-w, --workspace` | `string` | - | Scope output to selected workspaces. Accepts exact names, glob patterns, and `!`-prefixed negations, comma-separated or repeated |
| `--changed-workspaces` | `string` | - | Scope output to workspaces changed since the given git ref. Requires Git and conflicts with `--workspace`. A ref that Git cannot resolve is an error (exit code 2). |
| `--group-by` | `owner\|directory\|package\|section` | - | Group output by CODEOWNERS owner (`owner`), first path component (`directory`), workspace package (`package`), or GitLab CODEOWNERS section (`section`). Aliases: `team` and `codeowner` for `owner`, `workspace` and `pkg` for `package`, `gl-section` for `section`. |
| `--group` | `string` | - | Keep only matching groups from a `--group-by` health run. Accepts exact group keys, glob patterns, and `!`-prefixed negations, comma-separated or repeated. Project-level sections are not filtered. Supported by `fallow health` only |
| `--explain` | `bool` | `false` | Include metric definitions and rule descriptions in the output. JSON output adds the definitions under `_meta`. Human output prints a `Description:` line under each section header. |
| `--explain-skipped` | `bool` | `false` | Show per-pattern counts of skipped files: default duplicate ignores on `dupes` and `audit`, and built-in discovery ignores on `dead-code`, `audit`, and bare `fallow` |
| `--summary` | `bool` | `false` | Show only category counts without individual findings |
| `--ci` | `bool` | `false` | CI mode: equivalent to `--format sarif --fail-on-issues --quiet` |
| `--fail-on-issues` | `bool` | `false` | Exit with code 1 if findings are reported, including commands that normally exit 0 (`dupes`, and bare `fallow` in JSON, SARIF, CodeClimate, GitHub, comment, and review formats) |
| `--fail-on-findings` | `bool` | `false` | Fail audit on counted warnings. On other analyses, this is equivalent to --fail-on-issues |
| `--no-findings-gate` | `bool` | `false` | Disable default findings gates. Explicit thresholds and other gates still apply |
| `--sarif-file` | `string` | - | Write SARIF output to a file in addition to the primary `--format` output. Supported by bare `fallow`, `dead-code`, `architecture`, and `security`. The path must resolve inside the project root, its Git work tree, the CI workspace, or a temp directory |
| `--json-file` | `string` | - | Write the JSON report to a file in addition to the primary `--format` output, for example to keep the full report as a CI artifact while the log shows `human` output. The file holds what `--format json` prints; `--pretty` indents it, `--lean` changes stdout only. Supported by bare `fallow`, `dead-code`, `architecture`, `dupes`, `health`, `audit`, and `security`. The path must resolve inside the project root, its Git work tree, the CI workspace, or a temp directory |
| `-o, --output-file` | `string` | - | Write the report to a file instead of stdout, without ANSI colors, for any `--format`. Progress and confirmation messages stay on stderr. The path must resolve inside the project root, its Git work tree, the CI workspace, or a temp directory |
| `--report-path-prefix` | `string` | - | Prefix prepended to file paths in CI formats (`github-annotations`, `github-summary`, `codeclimate`, `pr-comment-github`, `pr-comment-gitlab`, `review-github`, and `review-gitlab`). CI platforms expect repository-root-relative paths, so projects in a subdirectory (such as `packages/app/`) need that prefix. Fallow detects the offset from the Git repository root automatically; pass this flag to override it, or pass an empty string to emit paths relative to `--root`. |
| `--fail-on-regression` | `bool` | `false` | Exit with code 1 if finding counts increase beyond `--tolerance` compared to a regression baseline. With `list --entry-weight`, fails if any entry point's eager source bytes grow beyond the tolerance instead of only reporting the change. |
| `--fail-on-stale-baseline` | `bool` | `false` | Exit with code 1 if a loaded `--baseline` has any entry that matches no finding in this run, or any health entry that can tighten to a lower severity bucket. Stricter than the default warning: fails on any stale or tightenable entry instead of waiting for a quarter of the baseline to go stale. Applies in every output format. JSON output always includes `gate_outcomes["stale-baseline"]`; this flag marks it `enforced`, sets the exit code to 1, and prints a line to stderr. Inactive if no baseline is loaded, on partial-project runs, on `health` or `dupes` in production mode, under `health --report-only`, or on `fallow audit` (which always analyzes changed files only); in those cases Fallow notes why the gate was skipped. |
| `--fail-on-baseline-growth` | `bool` | `false` | Exit with code 1 if a loaded baseline adds any key that was absent from the same baseline file at the base ref. Keeps committed baselines shrink-only: adding a finding and re-saving the baseline in the same commit fails this gate and lists each new key on stderr. Renamed files and moved lines produce new keys and count as growth. Compares against `--baseline-base`, or the `fallow audit` base (`--changed-since` or `--base`, then `FALLOW_AUDIT_BASE`, then the merge-base with the upstream or remote default branch). A baseline file that does not exist at the base ref passes with a note; an unresolvable base ref (such as in a shallow clone) exits with code 2. Applies to `dead-code`, `architecture`, `dupes`, `health`, `audit`, and bare `fallow`, and sets `gate_outcomes["baseline-growth"]` in JSON output. |
| `--baseline-base` | `string` | - | Git ref that `--fail-on-baseline-growth` compares the baseline against. Defaults to the `fallow audit` base resolution. Requires `--fail-on-baseline-growth` |
| `--fail-on-parse-error` | `bool` | `false` | Exit with code 1 if Fallow cannot parse a source file cleanly. Enables the `parse-error` gate: any file with a `source-parse-degraded` or `source-nesting-too-deep` entry in `workspace_diagnostics[]` fails the run and is listed in `gate_outcomes["parse-error"]`. Off by default because valid syntax newer than the parser can trigger parse errors. Applies to `dead-code`, `architecture`, `health`, `audit`, and bare `fallow`, in every output format. Also configurable via `failOnParseError` in the config file. `health --report-only` never fails a run. |
| `--tolerance` | `string` | `0` | Allowed finding count increase before flagging a regression (default: 0). With `list --entry-weight`, sets the allowed growth in eager source bytes per entry point as a byte count (for example `1024`) or percentage (for example `5%`). |
| `--regression-baseline` | `string` | - | Path to the regression baseline file. Without this flag, fallow uses `regression.baseline` from the config file. |
| `--save-regression-baseline` | `string` | - | Save the current finding counts as a regression baseline. Omit PATH to update regression.baseline in the discovered fallow config (or create .fallowrc.json when none exists), or pass PATH to write a standalone file. PATH must resolve inside the project root, its Git work tree, the CI workspace, or a temp directory |
| `--only` | `dead-code\|dupes\|health\|architecture` | - | Run only the specified analyses in bare combined mode (comma-separated). Values: `dead-code` (alias `check`), `dupes` (alias `duplication`), `health`, `architecture`. `--only architecture` runs the dead-code analysis and reports only import cycles, boundary violations and policy violations. `--only-analyses` is the version 4 name of this option. |
| `--skip` | `dead-code\|dupes\|health\|architecture` | - | Skip the specified analyses in bare combined mode (comma-separated). Values: `dead-code` (alias `check`), `dupes` (alias `duplication`), `health`, `architecture`. `--skip architecture` removes import cycles, boundary violations and policy violations from the dead-code section. `--skip-analyses` is the version 4 name of this option. |
| `--dupes-mode` | `strict\|mild\|weak\|semantic` | - | Override duplication detection mode in combined mode |
| `--dupes-near` | `bool` | `false` | Enable function-scoped near-miss clone detection in combined mode |
| `--dupes-threshold` | `string` | - | Override duplication threshold percentage in combined mode |
| `--dupes-min-tokens` | `string` | - | Override the minimum token count for a clone group in combined mode |
| `--dupes-min-lines` | `string` | - | Override the minimum line count for a clone group in combined mode |
| `--dupes-min-occurrences` | `string` | - | Override the minimum number of instances for a clone group in combined mode (must be >= 2) |
| `--dupes-skip-local` | `bool` | `false` | Report only the clone groups with instances in two or more directories in combined mode |
| `--dupes-cross-language` | `bool` | `false` | Enable cross-language duplicate detection in combined mode |
| `--dupes-ignore-imports` | `bool` | `false` | Exclude imports, re-exports and top-level static `require` bindings from duplicate detection in combined mode (default). Pass `--dupes-no-ignore-imports` to include them |
| `--dupes-no-ignore-imports` | `bool` | `false` | Include imports, re-exports and top-level static `require` bindings in duplicate detection in combined mode, overriding the default exclusion |
| `--dupes-ignore-symlinks` | `bool` | `false` | Exclude symlinked clone instances in combined mode |
| `--dupes-no-ignore-symlinks` | `bool` | `false` | Include symlinked clone instances in combined mode, overriding `duplicates.ignoreSymlinks: true` in the config file |
| `--score` | `bool` | `false` | Compute the health score in combined mode |
| `--trend` | `bool` | `false` | Compare current health metrics against the most recent saved snapshot. Implies `--score`. Snapshots are in `.fallow/snapshots/`. Without a snapshot, fallow prints a note to stderr and the run continues. |
| `--trend-from` | `string` | - | Compare current health metrics against a specific snapshot file in combined mode. Implies `--trend` and `--score` |
| `--save-snapshot` | `string` | - | Save a health snapshot for trend tracking in combined mode. Omit `PATH` to write under `.fallow/snapshots/`, or pass a path inside the project root, its Git work tree, the CI workspace, or a temp directory |
| `--coverage` | `string` | - | Path to Istanbul or raw V8 coverage data for measured CRAP scores in combined mode. Also settable via `FALLOW_COVERAGE` or `health.coverage` |
| `--coverage-root` | `string` | - | Absolute path prefix to strip from coverage file paths in combined mode. Also settable via `FALLOW_COVERAGE_ROOT` or `health.coverageRoot` |
| `--dupes-baseline` | `string` | - | Compare clone groups against a saved baseline in combined mode (created by `fallow dupes --save-baseline`) |
| `--health-baseline` | `string` | - | Compare health findings against a saved baseline in combined mode (created by `fallow health --save-baseline`) |
| `--include-entry-exports` | `bool` | `false` | Report unused exports in entry points instead of marking them as used |
| `--show-cascade` | `bool` | `false` | Include unused exports, types, class members, enum members, and namespace escapes inside unused files. Hidden by default (since deleting the file removes them) and counted in `cascade_hidden` |
| `--type-aware` | `bool` | `false` | Enable opt-in TypeScript type-aware analysis for project-wide symbol resolution. Does not emit compiler diagnostics or typed lint findings |
| `--no-type-aware` | `bool` | `false` | Disable type-aware analysis even if `typeAware.enabled` or `FALLOW_TYPE_AWARE` is set, keeping this run purely syntactic |
| `--type-aware-project` | `string` | - | Path to a TypeScript `tsconfig.json` file for type-aware analysis (repeatable) |
| `--type-aware-require` | `best-effort\|complete` | - | Control whether incomplete type-aware analysis is advisory (`best-effort`) or fails the gate (`complete`) |
| `--no-cache` | `bool` | `false` | Disable incremental caching |
| `--threads` | `string` | - | Number of worker threads to use |
| `--performance` | `bool` | `false` | Print per-stage timing breakdown |
<!-- generated:flags:global:end -->

Type-aware candidate decisions are `confirmed-used`, `contract-preserved`,
`confirmed-no-static-references`, `retained-abstained`, or
`retained-unresolved`. The first two remove a syntactic false positive.
Complete negative evidence keeps the finding and only makes a class member
automatically fixable when every owning project is complete, no contract or
dynamic gap exists, and the exact declaration hash still matches.
`fallow fix --type-aware --dry-run --format json --quiet` previews these
guarded edits.

## Combined Mode Flags

<!-- generated:flags:fallow-combined:start -->
| Flag | Type | Default | Description |
|---|---|---|---|
| `--only` | `dead-code\|dupes\|health\|architecture` | - | Run only the specified analyses in bare combined mode (comma-separated). Values: `dead-code` (alias `check`), `dupes` (alias `duplication`), `health`, `architecture`. `--only architecture` runs the dead-code analysis and reports only import cycles, boundary violations and policy violations. `--only-analyses` is the version 4 name of this option. |
| `--skip` | `dead-code\|dupes\|health\|architecture` | - | Skip the specified analyses in bare combined mode (comma-separated). Values: `dead-code` (alias `check`), `dupes` (alias `duplication`), `health`, `architecture`. `--skip architecture` removes import cycles, boundary violations and policy violations from the dead-code section. `--skip-analyses` is the version 4 name of this option. |
| `--production` | `bool` | `false` | Enable production mode: exclude test, story, and dev files, keep only start and build scripts, and report type-only dependencies |
| `--no-production` | `bool` | `false` | Disable production mode for every analysis, overriding `production: true` in the config file and `FALLOW_PRODUCTION`. Conflicts with `--production` |
| `--production-dead-code` | `bool` | `false` | Run dead-code analysis in production mode during a bare combined run. `FALLOW_PRODUCTION_DEAD_CODE` sets the same mode and takes precedence over `FALLOW_PRODUCTION`. |
| `--production-health` | `bool` | `false` | Run health analysis in production mode during a bare combined run. `FALLOW_PRODUCTION_HEALTH` sets the same mode and takes precedence over `FALLOW_PRODUCTION`. |
| `--production-dupes` | `bool` | `false` | Run duplication analysis in production mode during a bare combined run. `FALLOW_PRODUCTION_DUPES` sets the same mode and takes precedence over `FALLOW_PRODUCTION`. |
| `--dupes-mode` | `strict\|mild\|weak\|semantic` | - | Override duplication detection mode in combined mode |
| `--dupes-threshold` | `string` | - | Override duplication threshold percentage in combined mode |
| `--dupes-min-tokens` | `string` | - | Override the minimum token count for a clone group in combined mode |
| `--dupes-min-lines` | `string` | - | Override the minimum line count for a clone group in combined mode |
| `--dupes-min-occurrences` | `string` | - | Override the minimum number of instances for a clone group in combined mode (must be >= 2) |
| `--dupes-skip-local` | `bool` | `false` | Report only the clone groups with instances in two or more directories in combined mode |
| `--dupes-cross-language` | `bool` | `false` | Enable cross-language duplicate detection in combined mode |
| `--dupes-ignore-imports` | `bool` | `false` | Exclude imports, re-exports and top-level static `require` bindings from duplicate detection in combined mode (default). Pass `--dupes-no-ignore-imports` to include them |
| `--score` | `bool` | `false` | Compute the health score in combined mode |
| `--trend` | `bool` | `false` | Compare current health metrics against the most recent saved snapshot. Implies `--score`. Snapshots are in `.fallow/snapshots/`. Without a snapshot, fallow prints a note to stderr and the run continues. |
| `--save-snapshot` | `string` | - | Save a health snapshot for trend tracking in combined mode. Omit `PATH` to write under `.fallow/snapshots/`, or pass a path inside the project root, its Git work tree, the CI workspace, or a temp directory |
| `--coverage` | `string` | - | Path to Istanbul or raw V8 coverage data for measured CRAP scores in combined mode. Also settable via `FALLOW_COVERAGE` or `health.coverage` |
| `--coverage-root` | `string` | - | Absolute path prefix to strip from coverage file paths in combined mode. Also settable via `FALLOW_COVERAGE_ROOT` or `health.coverageRoot` |

These are global flags with behavior specific to bare `fallow` combined mode.
<!-- generated:flags:fallow-combined:end -->
