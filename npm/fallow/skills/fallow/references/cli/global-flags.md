# Global Flags

Available on all commands:

<!-- generated:flags:global:start -->
| Flag | Type | Default | Description |
|---|---|---|---|
| `path` | `string` | - | Limit reported findings to this file or directory (default: whole project). Fallow still builds the full project graph and narrows only the reported findings |
| `-r, --root` | `string` | - | Project root directory |
| `-c, --config` | `string` | - | Path to a config file (`.fallowrc.json`, `.fallowrc.jsonc`, `fallow.toml`, `.fallow.toml`, or `fallow.config.{ts,mts,js,mjs}`) |
| `--allow-remote-extends` | `bool` | `false` | Allow trusted config files to extend HTTPS URLs |
| `--code-config` | `allow\|deny` | - | Execution policy for JavaScript and TypeScript code config files (`allow` or `deny`) |
| `-f, --format` | `human\|json\|sarif\|compact\|markdown\|codeclimate\|pr-comment-github\|pr-comment-gitlab\|review-github\|review-gitlab\|badge\|github-annotations\|github-summary` | `human` | Output format |
| `--pretty` | `bool` | `false` | Indent JSON output for readability. Requires JSON output |
| `--lean` | `bool` | `false` | Compact JSON output for dead-code, health, and combined reports by omitting empty arrays and zero summary counts, grouping workspace diagnostics, capping health tables, and moving repeated action text to `_meta.actions`. Exits with code 2 on unsupported commands or non-JSON output. Run without `--lean` for the full diagnostic list and uncapped tables. |
| `--full-tables` | `bool` | `false` | With `--lean`, keep all rows in health tables (`hotspots`, `file_scores`, `large_functions`) |
| `-q, --quiet` | `bool` | `false` | Suppress progress output. On `audit`, print only actionable findings |
| `--changed-since` | `string` | - | Scope the findings to the files changed since this git ref (for example `main` or `HEAD~5`). Project-level dependency findings and clone groups with one changed instance stay in the report. With the default `new-only` gate, `fallow audit` also keeps each dead-code finding that the change introduced in another file, and leaves out the old dependency findings of an unchanged manifest. Replaces any per-package refs configured under `workspaces.changedSince` for this run. On `fallow project info --entry-weight`, compares the eager closure of each runtime entry with this ref instead. On `fallow project info --affected-tests`, selects the tests for the files changed since this ref. An unresolved comparison exits with code 2. |
| `--no-package-baselines` | `bool` | `false` | Ignore per-package refs in `workspaces.changedSince` for this run. Analyzes every workspace in full scope, such as when saving or gating a whole-project baseline. Global `--changed-since`, `--workspace`, and `--diff-file` scopes still apply. |
| `--diff-file` | `string` | - | Unified diff file for line-level scoping. Pass `-` to read from stdin. Project-level findings still appear. If both `--diff-file` and `--changed-since` are set, the diff controls finding scope while `--changed-since` controls file discovery |
| `--diff-stdin` | `bool` | `false` | Read a unified diff from stdin. Equivalent to `--diff-file -` |
| `--max-file-size` | `string` | - | Skip source files larger than this size in megabytes (default: 5). Pass `0` for no limit. Prevents out-of-memory errors from multi-megabyte generated or vendored files. Declaration files (`.d.ts`) are always analyzed. Skipped files are reported and excluded from analysis. Also settable via `FALLOW_MAX_FILE_SIZE`. |
| `--baseline` | `string` | - | Compare findings against a saved baseline file. Supported by bare `fallow`, `dead-code`, `architecture`, `duplication`, and `health`. For `migrate v4`, it names a saved baseline to convert. Other subcommands reject it. In bare combined mode, this applies to dead-code findings only. Set `baselines.health` and `baselines.duplication` for the other analyses |
| `--baseline-mode` | `identity` | - | Match health findings by file, function name and category |
| `--parent-run` | `string` | - | Correlate this run with a previous opt-in telemetry run. Used only for opt-in telemetry follow-up measurement. Not treated as a path, repository, package, or user identifier. |
| `--save-baseline` | `string` | - | Save the current findings as a baseline file. Supported by bare `fallow`, `dead-code`, `architecture`, `duplication`, and `health`; other subcommands reject it. In bare combined mode, this saves the dead-code baseline only; save the others with `fallow health --save-baseline health-baseline.json` and `fallow duplication --save-baseline duplication-baseline.json`. The path must resolve inside the project root, its Git work tree, the CI workspace, or a temp directory |
| `--no-baseline` | `bool` | `false` | Ignore files configured under `baselines` for this run. Cannot be combined with a baseline file flag. Unlike `--no-package-baselines`, this does not affect `workspaces.changedSince` refs |
| `--production` | `bool` | `false` | Enable production mode: exclude test, story, and dev files, keep only start and build scripts, and report type-only dependencies |
| `--no-production` | `bool` | `false` | Disable production mode for every analysis, overriding `production: true` in the config file and `FALLOW_PRODUCTION`. Conflicts with `--production` |
| `--production-dead-code` | `bool` | `false` | Run dead-code analysis in production mode during a bare combined run. `FALLOW_PRODUCTION_DEAD_CODE` sets the same mode and takes precedence over `FALLOW_PRODUCTION`. |
| `--production-health` | `bool` | `false` | Run health analysis in production mode during a bare combined run. `FALLOW_PRODUCTION_HEALTH` sets the same mode and takes precedence over `FALLOW_PRODUCTION`. |
| `--production-duplication` | `bool` | `false` | Run duplication analysis in production mode during a bare combined run. `FALLOW_PRODUCTION_DUPLICATION` sets the same mode and takes precedence over `FALLOW_PRODUCTION`. |
| `-w, --workspace` | `string` | - | Scope output to selected workspaces. Accepts exact names, glob patterns, and `!`-prefixed negations, comma-separated or repeated |
| `--changed-workspaces` | `string` | - | Scope output to workspaces changed since the given git ref. Requires Git and conflicts with `--workspace`. A ref that Git cannot resolve is an error (exit code 2). |
| `--group-by` | `owner\|directory\|package\|section` | - | Group output by CODEOWNERS owner (`owner`), first path component (`directory`), workspace package (`package`), or GitLab CODEOWNERS section (`section`). Aliases: `team` and `codeowner` for `owner`, `workspace` and `pkg` for `package`, `gl-section` for `section`. |
| `--group` | `string` | - | Keep only matching groups from a `--group-by` health run. Accepts exact group keys, glob patterns, and `!`-prefixed negations, comma-separated or repeated. Project-level sections are not filtered. Supported by `fallow health` only |
| `--explain` | `bool` | `false` | Include metric definitions and rule descriptions in the output. JSON output adds the definitions under `_meta`. Human output prints a `Description:` line under each section header. |
| `--explain-skipped` | `bool` | `false` | Show per-pattern counts of skipped files: default duplicate ignores on `duplication` and `audit`, and built-in discovery ignores on `dead-code`, `audit`, and bare `fallow` |
| `--summary` | `bool` | `false` | Show only category counts without individual findings |
| `--ci` | `bool` | `false` | CI mode: equivalent to `--format sarif --fail-on-findings --quiet` |
| `--fail-on-findings` | `bool` | `false` | Promote warnings to errors and fail on any clone group or security candidate. Error findings and configured thresholds already fail in every format. On audit, fail the verdict on counted warnings. Each finding keeps its severity |
| `--no-findings-gate` | `bool` | `false` | Report default findings verdicts without enforcing them. Explicit gates stay active. Do not combine with --fail-on-findings or --ci |
| `--report-only` | `bool` | `false` | Print findings and gate verdicts without failing the analysis on them. Invalid input, execution errors and incomplete required comparisons still fail |
| `--sarif-file` | `string` | - | Write SARIF output to a file in addition to the primary `--format` output. Supported by bare `fallow`, `dead-code`, `architecture`, and `security`. The path must resolve inside the project root, its Git work tree, the CI workspace, or a temp directory |
| `--json-file` | `string` | - | Write the JSON report to a file in addition to the primary `--format` output, for example to keep the full report as a CI artifact while the log shows `human` output. The file holds what `--format json` prints; `--pretty` indents it, `--lean` changes stdout only. Supported by bare `fallow`, `dead-code`, `architecture`, `duplication`, `health`, `audit`, and `security`. The path must resolve inside the project root, its Git work tree, the CI workspace, or a temp directory |
| `-o, --output-file` | `string` | - | Write the report to a file instead of stdout, without ANSI colors, for any `--format`. Progress and confirmation messages stay on stderr. The path must resolve inside the project root, its Git work tree, the CI workspace, or a temp directory |
| `--report-path-prefix` | `string` | - | Prefix prepended to file paths in CI formats (`github-annotations`, `github-summary`, `codeclimate`, `pr-comment-github`, `pr-comment-gitlab`, `review-github`, and `review-gitlab`). CI platforms expect repository-root-relative paths, so projects in a subdirectory (such as `packages/app/`) need that prefix. Fallow detects the offset from the Git repository root automatically; pass this flag to override it, or pass an empty string to emit paths relative to `--root`. |
| `--fail-on-regression` | `bool` | `false` | Exit with code 1 if finding counts increase beyond `--tolerance` compared to a regression baseline. With `project info --entry-weight`, fails if any entry point's eager source bytes grow beyond the tolerance instead of only reporting the change. With `mutation --compare`, fails if this run no longer detects a mutant that the saved report detects. Exits with code 2 if the two runs do not support a verdict. |
| `--fail-on-stale-baseline` | `bool` | `false` | Exit with code 1 if a loaded `--baseline` has any entry that matches no finding in this run, or any health entry that can tighten to a lower severity bucket. Stricter than the default warning: fails on any stale or tightenable entry instead of waiting for a quarter of the baseline to go stale. Applies in every output format. JSON output always includes `gate_outcomes["stale-baseline"]`; this flag marks it `enforced`, sets the exit code to 1, and prints a line to stderr. Inactive if no baseline is loaded. A required comparison that cannot run over the whole project exits with code 2. |
| `--fail-on-baseline-growth` | `bool` | `false` | Exit with code 1 if a loaded baseline adds any key that was absent from the same baseline file at the base ref. Keeps committed baselines shrink-only: adding a finding and re-saving the baseline in the same commit fails this gate and lists each new key on stderr. A line shift keeps the same finding key. Compares against `--baseline-base`, or the `fallow audit` base (`--changed-since` or `--base`, then `FALLOW_AUDIT_BASE`, then the merge-base with the upstream or remote default branch). A baseline file that does not exist at the base ref passes with a note; an unresolvable base ref (such as in a shallow clone) exits with code 2. Applies to `dead-code`, `architecture`, `duplication`, `health`, `audit`, and bare `fallow`, and sets `gate_outcomes["baseline-growth"]` in JSON output. For `fallow audit`, `audit.failOnBaselineGrowth` in the config also turns the gate on. |
| `--baseline-base` | `string` | - | Git ref that `--fail-on-baseline-growth` compares the baseline against. Defaults to the `fallow audit` base resolution. Requires `--fail-on-baseline-growth` |
| `--fail-on-parse-error` | `bool` | `false` | Exit with code 1 if Fallow cannot parse a source file cleanly. Enables the `parse-error` gate: any file with a `source-parse-degraded` or `source-nesting-too-deep` entry in `workspace_diagnostics[]` fails the run and is listed in `gate_outcomes["parse-error"]`. Off by default because valid syntax newer than the parser can trigger parse errors. Applies to `dead-code`, `architecture`, `duplication`, `health`, `audit`, and bare `fallow`, in every output format. Also configurable via `failOnParseError` in the config file. |
| `--tolerance` | `string` | `0` | Allowed finding count increase before flagging a regression (default: 0). With `project info --entry-weight`, sets the allowed growth in eager source bytes per entry point as a byte count (for example `1024`) or percentage (for example `5%`). |
| `--regression-baseline` | `string` | - | Path to the regression baseline file |
| `--save-regression-baseline` | `string` | - | Save the current finding counts in the specified regression baseline file |
| `--only-analyses` | `dead-code\|duplication\|health\|architecture` | - | Run only the specified analyses in bare combined mode (comma-separated). Values: `dead-code`, `duplication`, `health`, `architecture`. Use `--only-analyses architecture` for cycles, boundaries and policy rules. |
| `--skip-analyses` | `dead-code\|duplication\|health\|architecture` | - | Skip the specified analyses in bare combined mode (comma-separated). Values: `dead-code`, `duplication`, `health`, `architecture`. Use `--skip-analyses architecture` to omit cycles, boundaries and policy rules. |
| `--include-entry-exports` | `bool` | `false` | Report unused exports in entry points instead of marking them as used |
| `--show-cascade` | `bool` | `false` | Include unused exports, types, class members, enum members, and namespace escapes inside unused files. Hidden by default (since deleting the file removes them) and counted in `cascade_hidden` |
| `--type-aware` | `bool` | `false` | Enable opt-in TypeScript type-aware analysis for project-wide symbol resolution. Does not emit compiler diagnostics or typed lint findings |
| `--no-type-aware` | `bool` | `false` | Disable type-aware analysis even if `typeAware.enabled` or `FALLOW_TYPE_AWARE` is set, keeping this run purely syntactic |
| `--type-aware-project` | `string` | - | Path to a TypeScript `tsconfig.json` file for type-aware analysis (repeatable) |
| `--type-aware-require` | `best-effort\|complete` | - | Control whether incomplete type-aware analysis is advisory (`best-effort`) or fails the gate (`complete`) |
| `--type-aware-run-external-code` | `bool` | `false` | Allow trusted type-aware runs on `tsrs` to execute TypeScript content mappers (`runExternalCode`). Disabled by default and never configurable from repository config files. Also settable via `FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE` |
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
| `--only-analyses` | `dead-code\|duplication\|health\|architecture` | - | Run only the specified analyses in bare combined mode (comma-separated). Values: `dead-code`, `duplication`, `health`, `architecture`. Use `--only-analyses architecture` for cycles, boundaries and policy rules. |
| `--skip-analyses` | `dead-code\|duplication\|health\|architecture` | - | Skip the specified analyses in bare combined mode (comma-separated). Values: `dead-code`, `duplication`, `health`, `architecture`. Use `--skip-analyses architecture` to omit cycles, boundaries and policy rules. |
| `--production` | `bool` | `false` | Enable production mode: exclude test, story, and dev files, keep only start and build scripts, and report type-only dependencies |
| `--no-production` | `bool` | `false` | Disable production mode for every analysis, overriding `production: true` in the config file and `FALLOW_PRODUCTION`. Conflicts with `--production` |
| `--production-dead-code` | `bool` | `false` | Run dead-code analysis in production mode during a bare combined run. `FALLOW_PRODUCTION_DEAD_CODE` sets the same mode and takes precedence over `FALLOW_PRODUCTION`. |
| `--production-health` | `bool` | `false` | Run health analysis in production mode during a bare combined run. `FALLOW_PRODUCTION_HEALTH` sets the same mode and takes precedence over `FALLOW_PRODUCTION`. |
| `--production-duplication` | `bool` | `false` | Run duplication analysis in production mode during a bare combined run. `FALLOW_PRODUCTION_DUPLICATION` sets the same mode and takes precedence over `FALLOW_PRODUCTION`. |

These are global flags with behavior specific to bare `fallow` combined mode.
<!-- generated:flags:fallow-combined:end -->
