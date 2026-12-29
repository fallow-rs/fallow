# Fallow MCP Server Reference

The fallow MCP server (`fallow-mcp`) exposes fallow's analyses as agent tools. This is the full catalogue: each tool's kind, license, nearest CLI fallback, key params, plus the agent guidance the live tool schemas do not carry (CLI-fallback mapping, runtime-coverage confidence tiers, and `next_steps` dispatch). SKILL.md keeps only a short pointer; load this file when driving fallow through MCP.

The `generated:mcp-tools` and `generated:mcp-resources` tables below are regenerated from `fallow schema` by scripts/generate-agent-docs.mjs; edit the curated Description cells in place, never the identity columns.

## Tool catalogue

When using fallow via MCP (`fallow-mcp`), the following tools are available:

Use `analyze` with `kind: "dead-code"` and `only_rules: ["unused-deps", "misplaced-deps"]` to check unused packages and packages in the wrong section. The default `kind` is `combined`. Use `only_analyses` or `skip_analyses` for analyses and `only_rules` or `skip_rules` for rules.

With `kind: "duplication"`, use `only_rules: ["code-duplication"]` for clones or `only_rules: ["suppressions"]` for both marker rules. To omit one rule, use `skip_rules: ["stale-suppression"]` or `skip_rules: ["invalid-suppression-marker"]`. An empty `only_rules` list selects no findings. An empty `skip_rules` list excludes none. If the config sets a requested marker rule to `off`, check `workspace_diagnostics` for `requested-rule-off`. A `health` or `security` run also has this entry when the config turns off each rule that the run can report. Its `rules` array names them.

Set `findings_gate: false` to keep explicit gates active and report default verdicts without enforcement. The default is `true`. Set `fail_on_findings: true` to promote warnings. The default is `false`. On `audit`, `fail_on_findings` overrides `audit.failOnFindings`. A value of `true` fails the verdict on counted warnings and keeps each severity. Use `report_only: true` to disable all gate enforcement. `analyze` with kind `flags` rejects `findings_gate: false` and `fail_on_findings: true`, and `audit` with kind `decision-surface` rejects `findings_gate: false`, because these reports do not use them.

<!-- generated:mcp-tools:start -->
| Tool | Kind | License | CLI fallback | Key params | Description |
|---|---|---|---|---|---|
| `analyze` | analysis | free | `fallow --format json --quiet` | `kind`, `summary`, `files`, `only_rules`, `skip_rules`, `only_analyses`, `skip_analyses`, `changed_since`, `findings_gate`, `fail_on_findings`, `report_only` | Find unused exports, duplicate code, import cycles, complexity hotspots or feature flags. |
| `audit` | analysis | free | `fallow audit --format json --quiet` | `kind`, `summary`, `base`, `only_analyses`, `skip_analyses`, `findings_gate`, `fail_on_findings`, `report_only` | Review a diff and check gates against a Git base. |
| `inspect` | trace | free | `fallow inspect --format json --quiet` | `kind`, `target`, `file`, `queries` | Inspect a file or exported symbol and its consumers. |
| `trace` | trace | free | `fallow dead-code --type-aware --trace <file:export> --format json --quiet` | `kind`, `file` | Trace symbol chains, type-aware symbols, import paths, dependencies, clones or errors. |
| `guard` | analysis | free | `fallow guard --format json --quiet` | `files` | Check architecture rules before you edit files. |
| `fix_preview` | fix | free | `fallow fix --dry-run --format json --quiet` | `root` | Preview safe fixes for unused code without changing files. |
| `fix_apply` | fix | free | `fallow fix --plan <file> --format json --quiet` | `plan`, `root` | Apply approved fixes to source files. |
| `explain` | introspection | free | `fallow explain --format json --quiet` | `rule`, `tool` | Look up a rule or read a tool guide. |
| `security` | analysis | free | `fallow security --format json --quiet` | `candidates`, `files`, `summary`, `findings_gate`, `fail_on_findings`, `report_only` | Find security findings for review. |
| `mutation` | analysis | free | `fallow mutation --plan --format json --quiet` | `kind` | Use `kind: "plan"` to list mutants without tests. Use `inspect` with a saved report or plan file. Use `tasks` after a completed run. |
| `similar_code` | analysis | free | `fallow similar-code --format json --quiet` | `kind`, `files` | Find semantically similar code or inspect one candidate. |
| `coverage` | runtime-coverage | freemium | `fallow health --runtime-coverage <path> --format json --quiet` | `kind` | Check runtime coverage, hot paths, blast radius, importance and cleanup candidates. |
| `project` | introspection | free | `fallow project info --files --entry-points --plugins --format json --quiet` | `kind`, `sections`, `production`, `files` | List project entry points, plugins, architecture boundaries or suppressions. |
| `code_execute` | composition | free | - | `code`, `timeout_ms` | Combine read-only analyses with sandboxed JavaScript. |
| `feedback` | introspection | free | `fallow feedback --format json --quiet` | `message`, `submit`, `confirm` | Prepare feedback or submit a GitHub issue. |
<!-- generated:mcp-tools:end -->

Read `cli_commands` in `fallow schema` for each operation. Read `structuredContent` for the report. Check `exit_code` and `gate_outcomes`. Only `fix_apply` edits source files. Pass the entire approved `fix_preview` report as `plan`, including `protocol_version`, `fixes` and the nested `plan` object. Use the same root and scope. Use the CLI to save baselines and snapshots.

If the client supports form elicitation, `fix_apply` asks the user to confirm the plan before it writes. Read `confirmation` when `applied` is false. If the plan changed, run `fix_preview` again and get approval for the new plan. If the user declined or cancelled, or the request timed out or failed, stop and tell the user which fixes still need approval.

`feedback` with `submit: true` asks the user to confirm the issue title and body through form elicitation before creating a public GitHub issue. When the client does not support form elicitation, the server starts no `gh` process and returns `submitted: false` with the prefilled `new_issue_url` for the user to open.

## Resource catalogue

Resources contain read-only, compile-time reference documents. Use your client's resource tool to list them (`resources/list`, `resources/templates/list`) and read them (`resources/read`). These reads start no subprocess or analysis. The catalogue is static (no `subscribe`, no `listChanged`).

Every payload is JSON. Each content item carries the server version in `_meta.fallow_version`. The payload itself is the plain document, so schema resources remain valid strict JSON Schema. Cache by URI and invalidate the cache when the server version changes.

An unknown URI or rule returns a structured error. Its `data` lists the known URIs or the nearest rules. For an unknown rule, `data.code` is `unknown_rule`. The numeric code is `-32002` on protocol versions before 2026-07-28 and `-32602` from then on, so key on `data`.

Read `fallow://explain/{rule}` when you need only the reference document. `explain` with `rule` provides the tool equivalent. `rule` accepts the bare id (`unused-export`) or the namespaced rule id (`fallow/sql-injection`).

<!-- generated:mcp-resources:start -->
| Resource | Name | Kind | MIME | Description |
|---|---|---|---|---|
| `fallow://tools` | `tools` | static | `application/json` | MCP tool manifest: name, kind, one-line description, nearest CLI fallback, key params, license, and read-only flag for every tool |
| `fallow://rules` | `rules` | static | `application/json` | Every rule with its command, category, configurable flag, default severity, opt-in flag, fixable flag, docs URL, and explain resource URI |
| `fallow://explain` | `explain` | static | `application/json` | Index of every explainable rule with its one-line summary and the fallow://explain/{rule} URI to read |
| `fallow://task-matrix` | `task-matrix` | static | `application/json` | Agent task-to-command matrix: which read-only fallow command to run before deleting, refactoring, committing, or scoping work |
| `fallow://schema/config` | `schema-config` | static | `application/json` | JSON Schema of the fallow config file (same document as fallow schema config) |
| `fallow://schema/plugin` | `schema-plugin` | static | `application/json` | JSON Schema of a user-authored external plugin (same document as fallow schema plugin) |
| `fallow://schema/rule-pack` | `schema-rule-pack` | static | `application/json` | JSON Schema of a declarative rule pack (same document as fallow schema rule-pack) |
| `fallow://schema/similar-code-snapshot` | `schema-similar-code-snapshot` | static | `application/json` | Schema for the `similar_code` snapshot. Pass the snapshot from `kind = find` unchanged to `kind = inspect`. |
| `fallow://tools/{name}` | `tool-guide` | template | `application/json` | Per-flag detail for one MCP tool (payload shapes, unit vocabularies, suppression placements) kept out of its tools/list description; name is the wire tool name. Not every tool has a guide |
| `fallow://explain/{rule}` | `explain-rule` | template | `application/json` | Explain document for one rule (same payload as fallow explain <rule> --format json): name, summary, rationale, example, fix guidance, docs URL |
<!-- generated:mcp-resources:end -->

## Trace callers and callees

Call `trace` with `{"kind":"symbol-chain","file":"src/lib.ts","export_name":"parse","callers":true,"depth":1}` for direct callers.
Set `callees` alone to true for module imports and unresolved calls.
Omit both flags to trace both directions to depth two.
The default `limit` is 50 resolved callee hops. Read `callees_omitted` for the omitted count.
Set `limit` to zero for all resolved hops.

## How type-aware proof relates to the root trace

`trace` with `kind = symbol` is the only tool that returns a checker-backed `semantic` block
next to a syntactic root trace. The checker resolves actual reads through local
aliases, import types, namespace-qualified names, and barrels to the exact type
or value declaration. Import and re-export declarations alone are not reads.
The root trace stays authoritative for graph reachability and star ambiguity,
and its optional `direct_references_by_namespace` keeps type and value evidence
separate without changing the selected root `namespace`. Type-aware
reconciliation fails closed: unreachable-only, re-export-only, or
different-declaration evidence cannot suppress a syntactic finding. Treat an
ambiguous root as an abstention, and investigate any remaining mismatch before
deleting a symbol.

`trace` with `kind = symbol-impact` carries no `semantic` block and no root trace. Its top-level
checker evidence uses the same declaration-safe alias and namespace resolution
as `trace` with `kind = symbol`. A listed consumer's `relation` names the traced symbol's own
lane, not the consumer's syntax. Confirm a clean impact result with
`inspect` with `kind = export` or `trace` with `kind = symbol` before deletion when the graph reports
ambiguity or reachable references.

`inspect` with `kind = export` never carries a `semantic` block: it is API-backed in-process and answers from the graph alone.

## Scoped cloud reads

Use these reads when the project sends production coverage to Fallow Cloud. The CLI reads the key from `--api-key` or `FALLOW_API_KEY`; the MCP tools read `FALLOW_API_KEY` from the server environment only. Prefer the two scoped reads: they return only the functions or the deploy you ask about. `coverage` with `kind = cloud-context` downloads the evidence of every function and runs a full local analysis first, so keep it for whole-project questions.

| Question | CLI | MCP tool |
|:---------|:----|:---------|
| Is a changed function hot, cold, or tested? | `fallow coverage review-packet --repo <owner/repo>` | `coverage` with `kind = cloud-review-packet` |
| Did the last deploy change what runs? | `fallow coverage deployment-changes --repo <owner/repo>` | `coverage` with `kind = cloud-deployment-changes` |

**Before an edit.** Without `--file` or `--function`, `review-packet` sends the source files changed against the base (`--base`, then `FALLOW_AUDIT_BASE`, then the merge-base). Narrow it with `--file <path>` or `--function <file>:<name>[:<line>]`, both repeatable; over MCP pass `files[]` or `functions[{file, name, line?}]`. Per function, read:

- `hit_count`: the production call count. Rank hot functions by it, not by `prod_hit_count`, which counts tagged traffic only.
- `tracking_state`: `called`, `never_called`, or `untracked` in the current deployment.
- `covered_by_test`: `true`, `false`, or `null`. `true` means a test or CI run called the function. `false` means a test or CI run tracked the function and never called it. `null` means no test evidence, not "no test". A hot function with `covered_by_test: false` or `null` is a high-risk edit.
- `blast_radius.caller_count` and `blast_radius.caller_sites`: callers when the data exists; `null` is unknown, not zero.

An entry in `not_found` has no cloud data. Absence is not evidence that the code is cold.

**Before a delete.** Require both static and runtime evidence:

1. `fallow dead-code --trace <file>:<export>` (MCP `inspect` with `kind = export`) confirms the static side.
2. `period_tracking_state` is `never_called`. It covers the whole period, while `tracking_state` covers only the current deployment. A function with `period_tracking_state: "called"` never gets a `safe_to_delete` verdict.
3. `evidence_window.observed_hours` is large enough for the traffic of that code. An admin page, a yearly job, an error handler, or a flagged feature can stay unvisited for a long time: "never called" there means "not visited", not "dead". Ask the owner or keep the code.

**After a deploy.** `deployment-changes` compares `--sha` (default: git HEAD) with `--base` (default: the previous deployment with production runtime). Each function gets one kind: `stopped`, `new_not_called`, `heated_up`, `cooled_down`, `new_called`, or `unchanged`. Filter with `--change <kind>`, page with `--limit` (1 to 200) and `--cursor`. When `comparable` is `false`, report `reason` and claim no stop and no rate change: `head_warming_up`, `head_short_window`, and `head_insufficient_runtime` mean "try again later"; `no_base_deployment` means there is nothing to compare; `runtime_surfaces_differ`, `runtime_surfaces_unknown`, and `function_set_differs` mean the two deployments do not measure the same code. The report is context and never proves that a function is dead.

**Paths.** Open and edit files by `repo_path`. `file_path` is the path the runtime reported (for example `/app/src/x.ts` in a container) and often does not exist in the checkout.

## Hosted Fallow Cloud MCP server

Fallow Cloud also runs a hosted MCP server. It serves the production data of one organization and needs no local fallow install and no checkout. Use the local `fallow-mcp` when you also need static analysis. Use the hosted server when fallow is not installed. Also use it for the tools that only the hosted server has.

- Endpoint: `POST https://api.fallow.cloud/mcp`, Streamable HTTP transport with JSON responses only, no session.
- Auth: `Authorization: Bearer <key>`. Use a read-only key (`fallow_read_k1_`). A live key (`fallow_live_k1_`) also works, but it can write through the REST API. The server refuses an ingest-only key (`fallow_pub_k1_`) and a dashboard session.
- Connect Claude Code: `claude mcp add --transport http fallow-cloud https://api.fallow.cloud/mcp --header "Authorization: Bearer $FALLOW_API_KEY"`.
- Check the hosted tool list for the operation that corresponds to each local cloud view. The hosted server has its own tool names and parameters.
- The hosted server has no checkout. Supply explicit files or functions for a review packet and a commit SHA for deployment changes.
- `list_repos` lists the repositories of the organization that have production coverage.
- `tools/list` is the authority for the current tool set and the argument schemas.

| Hosted-only tool | Use it for |
|:-----------------|:-----------|
| `get_file_context` | One file before an edit: per function the usage, error groups, CPU time, never-run branches and production callers. `format: "text"` gives a short text form. |
| `verify_deployment` | After a deploy: did the listed `functions` or `files` run, do they have new error groups, are they slower or faster. Verdict `confirmed`, `attention`, `incomplete` or `awaiting_runtime`. |
| `list_errors` | Production error groups, newest first, with a symbolicated sample stack. Filter by `file`, `stable_id` or `sha`. |
| `get_branch_usage` | The source ranges of one file that never ran in production, for example an `if` arm or a `catch` block. |
| `get_runtime_dependencies` | The npm packages that loaded or ran in production for one deployment. A package without call data has `calls: null`. With `declared`, each package gets `loaded`, `not_loaded` or `untracked`. |
| `get_deployments` | The deployments of a repo, newest first. Use `git_sha` as `sha` for deployment changes or `verify_deployment`. |
| `get_repo_activation` | The setup step that is missing when another tool gives `repo_not_found`, `untracked` rows or `awaiting_runtime`. |

The hosted data is context. It never proves that code is dead: the delete rule of "Scoped cloud reads" applies here too. `untracked` and `null` mean "no data", not zero. The server cuts a result above `max_output_bytes` (default 60000, for `get_file_context` 12000). A cut JSON result has a `truncation` object, and a paged tool gives the cursor of the first row that it did not show. When a result does not fit after every cut, the tool gives the error `output_too_large`: raise `max_output_bytes` or narrow the request.

## Runtime source-map confidence for cloud runtime tools

| Values | Meaning | Agent action |
|:-------|:--------|:-------------|
| `resolved` + `high` | The source map resolved the generated position to original source. | Trust the file path and line number. Reference the original source confidently. |
| `fallback` + `medium` | A source map exists, but it did not cover this generated position. | Treat the file-level signal as approximate. Ask the developer to rebuild with denser source maps before making a precise edit. |
| `unresolved` + `low` | No matching source map was uploaded for this bundle and commit. | Ask the operator to upload the source map before acting on file-level coverage signals. |
| `null` + `null` | The row does not include source-map confidence metadata. | Treat the row as missing confidence metadata. Do not downgrade it to `low` without other evidence. |

## Shared params, JSON output, and next_steps

Most tools accept `root`, `config`, `no_cache`, and `threads` params. The `code_execute` tool takes `code`, optional `root`, `timeout_ms`, and `max_output_bytes`.

Set `summary: true` for counts without individual findings. Use it with any `analyze` kind, `audit` with kind `report` or `brief`, or `security`. This matches CLI `--summary --format json`. For dead code, architecture, duplication and health, use `group_by` to get counts for each group. Read `summary.total_findings`, `total_flags` for flags or `summary.security_findings` for security. A summary omits the finding lists. The exit code and gate outcomes stay the same.

Use `file` for one file and `files` for a list. Use `files` to limit dead-code and architecture reports, suppressions, security reports and similar-code searches. For project information, select `entry_points`, `files`, `plugins` or `boundaries` in one list, for example `sections: ["files", "plugins"]`. Mutation plans accept files and directories in `paths`.

For `project` with `kind: "info"`, `"boundaries"` or `"suppressions"`, set `production: true` to exclude tests and development files. Pass `production: false` to include them even when the server enables production mode. Omit `production` to use the server environment and project config. The setting affects file lists, boundary zone counts and suppression inventories for that call only.

| Task | Arguments for `inspect` |
| --- | --- |
| Get a file report | `{"kind":"target","target":{"type":"file","file":"src/lib.ts"}}` |
| Find file consumers | `{"kind":"file","file":"src/lib.ts"}` |
| Find export consumers | `{"kind":"export","file":"src/lib.ts","export_name":"parse"}` |
| Trace transitive impact | `{"kind":"impact-closure","file":"src/lib.ts"}` |
| Run batched graph and fact queries | `{"kind":"query","queries":[{"op":"graph.modules","params":{"minFanIn":3}}]}` |

For `inspect`, only `kind: "target"` accepts `workspace`. It scopes analysis evidence such as complexity. Consumer traces and impact closure follow references across the project. All `trace` kinds run across the project.

MCP subprocesses default to 120 seconds, except similar-code discovery and inspection which default to 15 minutes for cold local inference. A request that declares the MCP tasks extension (`io.modelcontextprotocol/tasks`) in its `_meta` client capabilities gets a task handle from `audit`, `mutation` with `kind = plan`, `similar_code` with `kind = find`, and `analyze` with type-aware analysis (from a parameter, `FALLOW_TYPE_AWARE` or `typeAware.enabled`). Poll `tasks/get` for the result and stop the run with `tasks/cancel`. A task run defaults to 30 minutes. `FALLOW_TIMEOUT_SECS` overrides each default. A tool response over 1,000,000 bytes is refused with `isError: true` and `code: FALLOW_MCP_SUBPROCESS_OUTPUT_LIMIT`; call again with the parameters in its `narrow` list. `FALLOW_MCP_MAX_OUTPUT_BYTES` sets that cap for the server, up to 16 MiB. Code Mode does not expose similar-code because its 30-second cap cannot satisfy that contract.

The server accepts a `root` only inside a root that the MCP client declares, or inside the working directory of the server when the client declares no root. A call without `root` uses the working directory of the server and gets the same check. A call with another `root` fails with `isError: true` and `code: FALLOW_MCP_ROOT_OUTSIDE_SCOPE`; a Code Mode host call with such a root fails too. When the client declares roots but the server cannot read them, the call fails with `code: FALLOW_MCP_CLIENT_ROOTS_UNAVAILABLE`. On protocol `2026-07-28`, the first call can return `input_required` with a `roots/list` request; answer it and call again. To analyze a sibling directory on purpose, start the server with `FALLOW_MCP_ALLOW_ANY_ROOT=1`. To permit `allow_remote_extends: true` on MCP calls, start the server with `FALLOW_MCP_ALLOW_REMOTE_EXTENDS=1`; without it, those calls fail with `code: FALLOW_MCP_REMOTE_EXTENDS_DISABLED` before any network request.

Every dead-code, health, and duplication finding in JSON responses includes a structured `actions` array for programmatic fixes or suppression.

`health.thresholdOverrides[]` lets projects keep known legacy functions visible as configured local ceilings instead of hiding them with suppressions. Each entry has `files` globs, optional exact `functions`, one or more of `maxCyclomatic`, `maxCognitive`, `maxCrap`, `maxUnitSize`, or `maxFileLines`, and optional `reason`. An entry that sets `maxFileLines` must leave `functions` empty, because the ceiling applies to whole files. Health JSON may include top-level `threshold_overrides[]` entries with `active`, `stale`, `insufficient`, or `no_match` status, and complexity findings that use an override carry `effective_thresholds` plus `threshold_source: "override"`. Each entry also names its `dimension` (`complexity` or `crap`), so one configured override yields one entry per dimension it participates in: group on `override_index` to count configured overrides. `insufficient` means the raised ceiling is still exceeded. An entry's `outstanding[]` lists every dimension the matched unit still breaches after the override applied, which is how an `active` override can sit next to a surviving finding.

`dead-code`, `health`, `duplication`, bare `fallow`, and `audit` JSON output may include a top-level `next_steps` array of read-only follow-up commands computed from the run's findings. Each entry is `{ id, command, reason }`. The `command` is runnable as-is (never a placeholder, never `fix` or any other mutating command); the stable kebab-case `id` (`setup`, `impact-report`, `trace-unused-export`, `trace-deprecated-export`, `trace-clone`, `complexity-breakdown`, `scope-workspaces`, `audit-changed`) maps to a verification step to run before acting, for example tracing an export before deleting it.

A leading `setup` step (command: `fallow setup agent install --dry-run`) appears only on unconfigured, non-CI projects with findings and doubles as an onboarding trigger; it disappears after setup or `fallow init --decline`.

An at-most-weekly `impact-report` step (command: `fallow project impact`) carries the local value digest when impact tracking has non-zero results; it may appear in a clean run.

When running via MCP, dispatch on the `id` to the matching tool or `code_execute` host call (`inspect` with `kind = export`, `trace` with `kind = clone`, `analyze` with `kind = health` with `complexity_breakdown: true`, `audit`) rather than shelling out the CLI string. The array is deduplicated, capped at three, and omitted when empty; set `FALLOW_SUGGESTIONS=off` to suppress it.
