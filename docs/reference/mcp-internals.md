# MCP internals

Use this reference for MCP tool contracts, typed execution, extensions, and
subprocess safety.

## Sources of truth

- `crates/types/src/mcp_manifest.rs` owns the tool inventory and shared
  metadata.
- `crates/mcp/src/server/mod.rs` registers the server and tool router.
- `crates/mcp/src/params.rs` owns request parameter types.
- `crates/mcp/src/tools/` owns tool-specific argument building and execution.
- `crates/mcp/src/tools/api_runtime.rs` runs supported tools through typed
  APIs.
- `crates/mcp/src/tools/fallback_policy.rs` lists the allowed child processes.
- `crates/mcp/src/tools/code_mode.rs` and `code_mode_subprocess.rs` own code
  execution and subprocess isolation.
- `crates/process/` owns shared descendant cleanup for MCP and type-aware
  sidecars.

Do not hand-copy the complete tool list into durable prose. Read
`MCP_TOOLS` or generated user documentation for the current inventory.

## Root scope

`crates/mcp/src/root_scope.rs` checks each call to a tool whose input schema
has a `root` property, in `call_tool` before the router dispatches it, on the
task route too. A tool without `root`, such as `explain`, needs no roots.

- The effective root must resolve inside a `file://` root of the client
  (`roots/list`). A missing, `null` or blank `root` is the server working
  directory. A client without the roots capability, or with
  an empty list, gets the server working directory as its only root.
- When the client declares roots but the request fails, times out or gives a
  result that does not parse, the call is refused with
  `FALLOW_MCP_CLIENT_ROOTS_UNAVAILABLE`.
- Before protocol `2026-07-28`, the server sends `roots/list`. From
  `2026-07-28`, it returns `InputRequiredResult` with the
  `fallow_client_roots` request and reads the answer from `inputResponses`
  on the retry.
- The answer is cached until `notifications/roots/list_changed` when the
  client declares `roots.listChanged`, and for 30 seconds otherwise.
- `code_execute` reads the scope of its call from a task-local value. The
  server host of the snippet process checks the root of each host call,
  with the same missing-root rule.
- The server uses the same resolved root for the scope check and config
  discovery. It resolves symbolic links and `..` before it searches parent
  directories.
- `FALLOW_MCP_ALLOW_ANY_ROOT=1` lets the client select any project. The server
  still checks input files and code configs. An explicit or discovered code
  config must stay inside the client roots, or inside the project scope
  when the server accepts any root.
- `allow_remote_extends: true` requires `FALLOW_MCP_ALLOW_REMOTE_EXTENDS=1` (or
  `true`) in the server environment. Without it, direct tool calls and Code Mode
  host calls that set `allow_remote_extends: true` fail with
  `FALLOW_MCP_REMOTE_EXTENDS_DISABLED` before any config load or network
  request.
- The fix runner checks write access to each file in an approved fix plan.
  Use the CLI to save a baseline or snapshot.

### Input files

The client roots limit the choice of project. A client can supply a regular
input file outside those roots. For example, a CI job can keep a baseline in
a temporary directory. The server checks the target of each symbolic link.
It refuses pipes, devices, sockets and other special files with
`FALLOW_MCP_INPUT_NOT_A_FILE` before it starts a tool or a Code Mode host call.

| Parameter | Base for a relative path | Accepted input |
|---|---|---|
| `config` | Server working directory | Config file |
| `flag_state`, `churn_file`, `report`, `mutants`, `trend_from` | Project root | Regular file |
| `baseline`, `regression_baseline`, `dead_code_baseline`, `health_baseline`, `duplication_baseline` | Project root | Regular file |
| `type_aware_projects` | Project root | List of TypeScript config files |
| `coverage` on `analyze` and `audit` | Project root | Coverage file or directory |
| `coverage` on the `coverage` tool, `runtime_coverage` | Server working directory | Coverage file or directory |

`coverage_root` maps paths in a coverage report. The fix and similar-code
tools accept inline JSON objects for `plan` and `snapshot`. File selectors
such as `file`, `files` and `paths` refer to project files.

The flag state, churn and mutation readers report JSON errors by line and
column. For a validation error, they identify the field or entry without
the value. The coverage reader hides text from files outside the project.
`crates/mcp/src/outside_config.rs` also hides config text outside both the
client roots and the project. It keeps the path and position or the name
of the invalid setting. List codes that quote only call arguments in
`ARGUMENT_CODES`. With `FALLOW_MCP_ALLOW_ANY_ROOT=1`, the server keeps the
original config error.

## Resources

Resources provide read-only, cacheable references compiled into the server.
An agent lists them with `resources/list` and `resources/templates/list`, then
reads them by URI with `resources/read`. These requests start no subprocess
and run no analysis. Clients cache by URI. Hosts such as Claude Code still
use a resource tool to read them, so resources do not save a tool call. Use
tools for operations that depend on a project root.

Sources of truth:

- `crates/types/src/mcp_manifest.rs` owns the resource catalogue
  (`MCP_RESOURCES`: URI, name, description, MIME type, template flag) and the
  URI scheme constants. Catalogue order is wire order.
- `crates/mcp/src/resources.rs` renders every payload in-process and owns the
  `fallow://explain/{rule}` template expansion. The logic lives in free
  functions because rmcp's `RequestContext` cannot be constructed in tests;
  the `ServerHandler` methods in `crates/mcp/src/server/mod.rs` are one-line
  delegators.
- `crates/mcp/src/tool_guides.rs` owns the authored note, summaries, and detail
  strings served by the `fallow://tools/{name}` guide template.
- Catalogue, explanation, task-matrix, and schema payloads use shared crates:
  `fallow_types::mcp_manifest`
  (tools), `fallow_output::explain` plus `fallow_types::finding_meta` (rules,
  explain index, explain documents), `fallow_types::task_matrix` (task
  matrix), and `crates/mcp/src/schemas.rs` (config, plugin, and rule-pack JSON
  Schemas, plus zero-config rule severities). `fallow schema` reads the same
  sources, so the `mcp_resources`, `mcp_tools`, `rules`, and
  `task_matrix` manifest blocks and the resources agree by construction.

Contract rules:

- Every resource is `application/json`. The server version travels in the
  content item's `_meta.fallow_version`, never inside the payload, so the
  schema documents stay valid strict JSON Schema and a cached copy is still
  self-describing; clients cache by URI and invalidate on server version.
  rmcp 3.1 exposes `ttl_ms` / `cache_scope` hints on the initialize result
  only, so per-resource caching stays client-side.
- The catalogue is compile-time constant. Declare neither `subscribe` nor
  `listChanged`; a client that sees them opens subscriptions the server
  never notifies.
- Static resources carry an exact `size` and `audience: ["assistant"]`
  annotations with a higher `priority` on `fallow://tools` and
  `fallow://task-matrix` than on the schemas. No `lastModified`: compiled-in
  data has no meaningful mtime.
- The URI family is the authority (`fallow://tools`, not `fallow:///tools`).
  The exact strings are pinned as literals in
  `crates/mcp/src/server/tests/resources.rs`; the difference is invisible in
  prose and breaks template matching on the wire.
- Schema resources are byte-for-byte the CLI schema documents
  (`fallow schema config`, `fallow schema plugin`, `fallow schema rule-pack`);
  the explain template is exactly the `explain` with `rule` tool payload.
- A `fallow://tools/{name}` miss distinguishes its two causes. A registered
  tool with no long-form guide answers `code: "no_tool_guide"` with
  `registered_tool: true` (the `tools/list` description is the whole
  contract); a name that is not a fallow MCP tool answers
  `code: "unknown_tool"` with `registered_tool: false` (correct the name).
  Membership is tested against `MCP_TOOLS`, so a new tool inherits the split
  without a resources-side change.
- Unknown URIs and unknown rules return a structured
  `resource_not_found` error whose `data` lists the known URIs and templates,
  or the nearest explain URIs plus the index URI. The wire code depends on the
  negotiated protocol: rmcp sends `-32002` to peers on protocol versions
  before 2026-07-28 and rewrites it to `-32602` (invalid params) for
  2026-07-28 and later; `data` is preserved either way, so clients should key
  on `data`, not the code.
- Adding a resource: add the `MCP_RESOURCES` row, add its renderer arm in
  `crates/mcp/src/resources.rs`, pin the URI in the resource tests, and run
  `npm run generate:contracts` so `capabilities.json` and the generated
  `references/mcp.md` resource table update. `manifest_sync.rs` fails until
  the manifest and the live catalogue agree on names, URIs, MIME types, and
  template placement.

## Skills

The server serves the released skills (`npm/fallow/skills/<name>/`) through
the skills extension (`io.modelcontextprotocol/skills`, SEP-2640). A client
gets the skill of the same version as the tools, with no separate install.

- `crates/output/build/embed_skills.rs` embeds the skill files at build time.
  `fallow setup agent install` writes the same table to disk.
- `crates/mcp/src/skills.rs` answers `skills/list` and `skills/get`, and
  serves each file through `resources/read` at `skill://<name>/<path>`. Each
  manifest entry carries the SHA-256 digest and the byte size of the served
  bytes. The frontmatter keeps every field of `SKILL.md`.
- The server declares the extension only when the build embeds at least one
  skill and `FALLOW_MCP_SKILLS` does not turn it off. A crates.io source build
  has no skill trees, so it declares none.
- `fallow setup agent install` also writes the skills to disk. It then sets
  `FALLOW_MCP_SKILLS=off` in the MCP entry, so a client does not show each
  skill twice. An entry whose only extra key is that `env` stays
  fallow-managed. `MCP_SKILLS_ENV` in `crates/types/src/mcp_manifest.rs`
  holds the name for both crates.
- Results carry `ttlMs` of one hour and `cacheScope: "public"`: the skills
  change only with the binary.
- An unknown `skill://` URI returns `-32602`. The error data lists the files
  of the named skill, or every served skill.
- The manifest lists every file, so the server does not declare
  `directoryRead`.
- Each served file stays at or below 50,000 characters. Claude Code saves a
  larger MCP response to a file, and the agent must then read that file in
  parts. For this reason the CLI reference of the `fallow` skill has one file
  per command under `references/cli/`, and `references/cli-reference.md` is
  the command index. `embed_skills.rs` embeds each `.md` file of that folder.
  `served_skill_files_fit_in_one_response` in
  `crates/mcp/tests/integration/resources.rs` enforces the limit.
- Skill files are not in the `fallow://` catalogue and not in
  `resources/list`.
- `crates/mcp/tests/integration/resources.rs` compares each served file with
  the released file, byte for byte. To check a build by hand, run
  `npx @modelcontextprotocol/inspector --cli target/debug/fallow-mcp --method skills/list --verify --require-digests`.

## Contract rules

- Run offline analysis in the server. Direct tools and Code Mode use the
  same runners. Only Connect, coverage, `cargo-fallow` and the Code Mode
  worker have separate process routes.
- An optional scope with a blank text counts as not set. `drop_blank_scopes` in
  `crates/mcp/src/routes.rs` removes it before a tool reads its arguments. The
  scopes are `root`, `config`, `workspace`, `changed_since`,
  `changed_workspaces`, `base` and `package`. A new optional scope needs its
  name in `OPTIONAL_SCOPES`. Code Mode does the same in
  `CodeModeTool::resolve`, before the root check.
- Keep the three routes equal on the rules a caller acts on:
  - The direct subprocess route (`captured_output_result`) and Code Mode
    (`code_mode_subprocess::normalize_output`) call one exit-code policy,
    `cli_exit_body`. An exit 1 run that requires complete type-aware evidence
    and reports it incomplete is an error on both.
  - The subprocess route and the typed route (`api_runtime::json_success`)
    share the server cap and the over-limit body (`over_limit_result`, code
    `FALLOW_MCP_SUBPROCESS_OUTPUT_LIMIT`). The `context` field is
    `subprocess` or `typed`.
  - The server cap is 1,000,000 bytes by default, the same as the default
    result cap of Code Mode. `FALLOW_MCP_MAX_OUTPUT_BYTES` sets it for the
    server, up to 16 MiB (clamped to `1024..=4000000` for `code_execute`, where
    it sets both the default and the upper bound). A call's `max_output_bytes`
    can only lower it.
    The cap bounds the response and the memory of the server. It does not
    make a response fit a context window: 1,000,000 bytes of JSON is more
    than 200,000 tokens. A host applies its own limit to a result below the
    cap. For example, Claude Code saves a text result over 50,000 characters
    to a file, and the agent reads that file. A lower default refuses
    results that such a host keeps intact, so the default stays at the Code
    Mode value.
  - A tool whose result can pass 50,000 characters declares
    `_meta["anthropic/maxResultSizeChars"]` in `tools/list`, with the value
    `LARGE_RESULT_MAX_CHARS` (200,000) from `server/mod.rs`. Claude Code then
    keeps a result up to that size in the conversation (its ceiling is
    500,000). A larger result goes to a file, and a result over the server
    cap is refused. The limits apply in this order: 50,000 characters, then
    the declared value, then the server cap in bytes. The value keeps a
    filtered or small report inline. A whole report of a mid-size project is
    often larger, and it still goes to a file that the agent can filter.
    `crates/mcp/src/server/tests/tool_meta.rs` pins the tools that declare
    the large result limit.
  - No tool declares `_meta["anthropic/alwaysLoad"]`. An upfront tool puts
    its description and its input schema into every session, and Claude
    Code cuts that description at 4,096 characters. The server instructions
    already name the entry points, so an agent finds them through tool
    search. Claude Code also cuts the server instructions at 4,096
    characters. `crates/mcp/src/server/tests/tool_descriptions.rs` checks
    `INSTRUCTIONS` plus
    `SKILLS_INSTRUCTION` against that cut.
  - The over-limit body carries `narrow`: the parameters of the refused tool
    that make its output smaller. `tools/narrow.rs` owns the table. A drift
    test checks each name against the input schema of its tool. A tool
    without a row omits `narrow`. Add a row when a new tool gets a filter,
    `top`, or `limit` parameter.
  - Every spawned CLI reads stdin from the null device unless the tool sends
    bounded input. The server reads JSON-RPC frames from its own stdin, and a
    child must not consume them.
- Return structured results and structured errors. Do not require clients to
  parse human output.
- Return the CLI report in `structuredContent` and the serialized JSON in
  the text block for clients that read only text. Apply the result cap to
  the report. Read `exit_code` and `gate_outcomes` from that report.
- Check `protocol_version` on external reports before a client or sandbox
  receives them. `FALLOW_MCP_PROTOCOL_MISMATCH` identifies the binary.
  The engine verifies the manifests and binary hashes of signed extensions.
  The extension checks the host version before it accepts a command.
- `crates/mcp/src/routes.rs` combines the variants into a flat input schema.
  Check the selected variant before execution. A parameter for a different
  variant must name the choices that accept it. Keep the selector `kind` out of
  the private handler input.
- `only_analyses` and `skip_analyses` choose analyses.
  `only_rules` and `skip_rules` choose rules.
  See [the v4 migration table](../backwards-compatibility.md#mcp-calls).
- Keep parameter names, defaults, license metadata, read-only status, and tool
  descriptions synchronized with the shared manifest.
- Every dead-code finding carries a `finding_id` (`dc1:<rule>:<hash>`).
  `run_engine_owned_dead_code_pipeline` stamps it once, before the filters,
  so a finding has the same id across surfaces. If an id is absent from
  a scoped run or a run with other config, its status is unknown.
- `analyze` with `kind = architecture` runs the architecture report in
  process. The runner applies the dead-code baseline and grouping.
  The dead-code report also includes architecture findings.
- `mutation` with `kind = plan` and `mutation` with `kind = inspect` are the read-only halves of
  `fallow mutation`. `mutation` with `kind = plan` calls `fallow_mutation_runner::plan_mutation` in
  process and serializes with
  `fallow_output::serialize_mutation_plan_json_output`, so its envelope is the
  `fallow mutation --plan` JSON, with `kind: "mutation-plan"`. Its
  `max_mutants`, `mutants_per_line` and `function_scope` params map to the
  CLI flags of the same name, and an omitted param falls back to the
  `mutation.mutantsPerLine` and `mutation.functionScope` config keys. The
  `skipped` param maps to `--skipped`.
  The `inspect` and `tasks` actions read a report in process. A relative
  `report` resolves against `root`. Without it, the runner reads
  `<cache dir>/mutation/last-report.json`. The `root`, `config` and
  `allow_remote_extends` parameters select that cache directory.
  Only `inspect` accepts a plan as a report. Both actions accept
  `mutants` to read authored mutants. No MCP tool runs
  mutants in version 1: a run executes the tests of the project, so the agent
  host decides it through the CLI. The descriptions name `fallow mutation`
  for that reason. Code Mode refuses the three tools and names the
  standalone tools.
- The server publishes 15 tools by default. The serialized `tools/list` response
  must fit in 24,000 bytes. Keep each description within 250 characters. Put
  long explanations in `crates/mcp/src/tool_guides.rs`. Read one guide through
  `fallow://tools/{tool}` or `explain` with `tool`.
- `fix_apply` and `feedback` set `read_only` to false. Only `fix_apply` sets
  `modifies_source` to true. The manifest test checks the live annotations.
- `cli_commands` in `fallow schema` maps each operation to a CLI command.
  The server uses the same keys to validate the telemetry operation.
- Preserve project-relative paths in analysis results.
- Rule severity, including per-path `overrides[].rules`, is resolved by the
  programmatic runtime through `fallow_engine::dead_code::apply_rule_severities`
  before results reach a tool, on the dead-code route and on the decision
  surface alike, so a decision is never framed from a finding a rule turns off.
  MCP tools receive an already-resolved result set and must not filter by rule
  themselves; that would put project policy in a protocol adapter and let the
  two implementations drift.
- Fix tools that change source expose preview and explicit confirmation
  semantics.
- Apply bounded timeouts and clean up the complete owned process tree on
  completion, cancellation, or timeout.
- Never inherit unbounded environment or filesystem authority into code mode.
- Use `code_mode_alias` in the tool manifest to expose a read-only tool
  in `code_execute`. A host call uses the same public name and parameter
  checks as its standalone tool. The alias `analyze` includes the combined
  report. Use `fallow.analyze({ kind: "health" })` for a health report.
- Each Code Mode host call has exactly one backing, `CodeModeBacking::Api` or
  `CodeModeBacking::Subprocess`, derived from the single `api_route` match that
  also performs the dispatch, so no tool can be listed as in-process without a
  route. `fallow-engine` cancellation is cooperative: a deadline or a client cancel sets the call's
  token and the analysis stops at its next pipeline stage boundary, or inside
  the per-file parse loop, which is the one place work stops per item. That has
  no upper bound, because duplication detection and the dead-code detectors
  hold no check once entered and are each seconds of work on a large
  repository. The host can stop a subprocess at its deadline.
  The server counts work that continues past a deadline or cancellation
  until that work stops. When the count reaches its limit, direct typed calls
  (`FALLOW_MCP_QUEUE_FULL`) and Code Mode in-process host calls both get a
  retry error (`The analysis queue is full. Retry this call.`). Direct typed
  calls and `code_execute` also share one active concurrency semaphore
  (`MAX_CONCURRENT_ANALYSES = 4`), so concurrent calls wait up to their
  deadline or cancellation instead of stacking unbounded blocking workers.
- `BOUNDARY_JS` in `code_mode_json.rs` turns the params of a host call into
  JSON text in one pass. It takes its intrinsics before the snippet runs. The
  check and the text come from the same read, so a getter cannot
  give a second value. The pass refuses a non-finite number with its path and
  stops after `MAX_PARAM_VALUES` values. A host call from a getter or a
  `toJSON` method of the params is refused.
- Host calls are memoized per snippet, keyed on the tool plus its merged params
  in canonical form (object keys sorted, array order preserved), so
  `{ a: 1, b: 2 }` and `{ b: 2, a: 1 }` are one entry. A hit spawns nothing,
  spends no `max_host_calls` slot, and charges no output bytes, but still
  appears in `calls[]` with `cache_hit: true` so the trace stays honest. Only
  successful calls are memoized, the cache lives in `CodeModeState`, and it
  dies with the snippet: nothing persists between `code_execute` invocations.
  The cache is therefore bounded by `MAX_HOST_CALLS` entries and by
  `max_output_bytes` in total size.
- The `calls[]` trace is bounded independently, at `MAX_RECORDED_CALLS`
  entries, reported as `limits.max_recorded_calls`. Dispatches and refusals
  each have a budget, but a memo hit spends neither, so without this bound a
  snippet looping one cached call would grow the response envelope without
  limit while every documented limit still reported as respected. Past the
  bound the host calls still run and still return; only their trace entries
  are dropped, and the response carries `calls_omitted` with the count. The
  field is absent when nothing was dropped, so an ordinary response keeps the
  shape its consumers already parse.
- `fallow.all(requests)` is the fan-out. It runs in Rust, not in JS: the
  sandbox stays synchronous and promise-free, and the call blocks until every
  element has resolved. Elements are returned positionally aligned with the
  requests as `{ ok, value }` or `{ ok, error }`, so a batch degrades per
  element rather than as a whole; only whole-batch problems (a non-array
  argument, an element that is not an object carrying a `tool` string, more
  elements than `max_host_calls`, a batch bigger than the remaining budget, an
  expired deadline) throw. Every element goes through the
  same `resolve` (tool allowlist, `root` merging, memo key), the same shared
  deadline, and the same output accounting as a single call, and the accounting
  is applied in element order so the response does not depend on which element
  finished first. The output budget is shared, not per element: what is left of
  `max_output_bytes` is divided evenly across the dispatches a batch makes, so a
  fan-out reads at most `max_output_bytes` in total. Dividing up front rather
  than charging on arrival is what keeps the outcome independent of which worker
  reported first. Subprocess-backed elements overlap on a worker pool capped at
  `MAX_BATCH_CONCURRENCY`; in-process elements run one at a time on the calling
  thread, because `fallow-engine` stops only cooperatively and two concurrent
  in-process analyses would be exactly the pile-up the abandoned-call
  accounting exists to prevent.
- `max_output_bytes` bounds two independent things: the total fallow JSON read
  by host calls, and the serialized snippet result. The result is the only part
  of a Code Mode response that enters the calling agent's context, so an
  oversized one is refused with `ok:false`, `truncated:true`, `result_bytes`,
  and a short `result_preview`, never returned whole and never truncated into
  invalid JSON. The envelope's `error` string is clamped the same way, at
  `max_output_bytes` or a 4 KiB floor, whichever is larger, so a structured
  programmatic error stays readable while a thrown megabyte does not reach the
  agent.
- The sandbox denies dynamic code compilation, not just the `Function` global.
  Undefining the binding leaves the intrinsic reachable through
  `(function () {}).constructor`, so a hardening prelude replaces the
  `constructor` slot on the function, async-function, generator-function, and
  async-generator-function prototypes with a non-configurable `undefined`
  before the snippet runs. `harden_globals` stays a denylist, so a test
  enumerates `globalThis` own property names against a reviewed allowlist: a
  runtime upgrade that adds a global fails the build instead of widening the
  sandbox silently.
- Host calls refused before dispatch (unknown or unsupported tool name,
  malformed params, an output budget with nothing left to spend) run no
  analysis and read no output, so they do not spend the `max_host_calls`
  budget. The budget counts dispatches rather than `calls[]` entries, so
  neither a rejection nor a memo hit shrinks what a later distinct call can
  spend. Every such refusal is charged to `max_rejected_host_calls` instead,
  which is what keeps a snippet looping over bad names, or over a spent output
  budget, from spending an analysis budget it never used; the recorded tool
  name is clamped as well, so an unvalidated `fallow.run` argument cannot
  inflate the response envelope. Bounding the trace itself is a separate
  concern, handled by `max_recorded_calls` above.
- Keep tool ordering deterministic.
- The `audit` and `analyze` with `kind = health` typed routes resolve Istanbul coverage
  through `fallow_engine::programmatic::coverage::resolve_coverage_inputs` with the CLI's
  precedence (tool parameter, then `FALLOW_COVERAGE` / `FALLOW_COVERAGE_ROOT`,
  then `health.coverage` / `health.coverageRoot`). `tools/api_runtime.rs`
  reads the env vars once at the adapter boundary
  (`resolve_typed_coverage_inputs` takes the layer as `None` on every
  production call and injects it only in tests) and loads the config's
  `health` section through `fallow_engine::programmatic::load_health_config` only when a higher
  layer leaves an input unset, so MCP and the CLI score CRAP
  from the same map (#2368). Three known costs of that boundary: the lazy load
  parses the project config once more than the analysis context does (a second
  remote fetch for a config using `extends` over HTTPS with
  `allow_remote_extends`); `FALLOW_INVALID_COVERAGE_PATH` always reports
  `context: health.coverage` because the existence check runs inside
  `validate_complexity_options`, which does not receive the winning layer,
  while the sibling `FALLOW_INVALID_COVERAGE_ROOT` names its layer; and
  coverage resolution runs ahead of the `run_health` / `run_audit` option
  validation, so a call that is invalid in two ways (a rejected coverage input
  and, say, `threads: 0`) reports the coverage error, which is also the order
  the CLI reports them in.
- The `audit` typed route reads the `audit` config section with the CLI's
  precedence: a `gate`, `worsened`, `fail_on_findings` or `css_deep`
  parameter wins, then `audit.gate`, `audit.worsened`,
  `audit.failOnFindings`, `audit.css` and `audit.cssDeep`, then the
  defaults. A `gate_test_files` parameter wins over `audit.gateTestFiles`
  in the same way. The server rejects invalid `worsened` and `gate` values. `css: false` turns
  styling off, as `--no-css` does, but `css: true` cannot override
  `audit.css: false`, because the CLI has no flag for that. `fallow_engine::programmatic::run_audit` resolves the
  section after it loads the config, so an unset `AuditOptions` field means
  "use the config". The typed runners apply the baseline keys as the CLI
  does. `fallow_engine::baseline::effective_baseline` picks each file with the
  CLI precedence: the dead-code, circular-dependency, boundary, architecture,
  health, duplication and combined runners read the top-level `baselines`
  section. The audit head pass reads the same keys. The audit base pass applies no baseline. The entry point records the
  files on its `ProgrammaticAnalysisContext`, and each analysis reads its file
  from there, so the shared-session paths of combined and audit apply them
  too. A key that names a missing file fails with
  `FALLOW_CONFIG_BASELINE_MISSING`. The `no_baseline` parameter sets
  `AnalysisOptions::no_baseline` in direct tools and Code Mode.
- For type-aware analysis the server supplies a companion and selects
  `TypeAwarePolicy::Configured`. An explicit `type_aware` value takes
  precedence over `FALLOW_TYPE_AWARE`, `audit.typeAware` for audit, and
  `typeAware.enabled`. Set `type_aware: false` to request syntactic analysis.
  The differential tests compare the semantic evidence, completeness,
  gate outcomes and exit code with the CLI.
- `trace` with `kind = symbol` and `trace` with `kind = symbol-impact` expose exact TypeScript evidence for
  Fallow-owned project questions. They do not expose compiler diagnostics or
  typed lint findings.

## Fix confirmation

`fix_apply` asks the user to confirm before it writes when the client
declares form elicitation (`elicitation.form`, or a bare `elicitation: {}`).
Every call requires a `plan` from `fix_preview`, including a call from a
client without form support. The server passes the approved plan to the shared fix runner.
The runner checks it against the current files before it writes. See `crates/mcp/src/tools/fix_confirm.rs` and the tests in
`crates/mcp/src/server/tests/fix_confirmation.rs`.

- An empty plan applies without a
  question. The form message names the fix count, the file count, the count
  per fix type and the count of skipped fixes. The form has one boolean
  field, `apply`, default `true`.
- A dry run that exits 2 for a `content_changed` or `mixed_line_endings`
  skip still holds the full plan, so the form shows it. A dry run that fails
  with no fix envelope, such as a config error, returns that error.
- Protocol `2026-07-28` forbids server-to-client requests. On that revision
  the call returns `InputRequiredResult` with the form under the key
  `confirm_fix_apply`. The client calls again with `inputResponses` and the
  echoed `requestState`.
- `requestState` holds a digest of the planned fixes. The retry runs the dry
  run again. When the digest differs, the server sends a new form, so the
  user confirms the plan that runs. The digest detects a stale plan. It is
  not a credential.
- Earlier revisions get an `elicitation/create` request inside the call. The
  server waits at most 10 minutes (`CONFIRM_TIMEOUT`). This wait is outside
  `FALLOW_TIMEOUT_SECS`, which bounds each subprocess. A cancel of the tool
  call ends the wait and sends `notifications/cancelled` for the form, so the
  client closes it. After an accept, the server runs the dry run again and
  writes only when the plan is the confirmed plan.
- A confirmed call runs the fix analysis two times on the earlier revisions
  (dry run and apply, plus the check after an accept) and three times on
  `2026-07-28` (dry run, dry run on the retry, apply).
- An accept is a yes only when `apply` is `true` or absent. A decline, a
  cancel, any other `apply` value, a timeout, a failed request or a changed
  plan returns a non-error result with `applied: false`, `confirmation`
  (`declined`, `cancelled`, `timed_out`, `failed` or `plan_changed`),
  `planned_fixes`, `planned_files` and `message`. No file changes. The
  messages tell the agent not to apply the fixes in another way.
- A `claude -p` or Agent SDK session cancels the form, unless an
  `Elicitation` hook answers it. Claude Code 2.1.332 returned
  `confirmation: "cancelled"` at once on both routes.
- Code Mode refuses `fix_apply`, so no route writes without the form.
- A confirmation as the `input_required` state of a task is not in this
  version.

## Feedback confirmation

`feedback` previews by default and never runs `gh`. A call with `submit: true`
requires `confirm` (the preview's `feedback.digest`) and human confirmation
before `fallow feedback --yes` invokes `gh issue create`:

- The server first runs `fallow feedback` without `--yes` to validate the
  fields and obtain the exact `title`, `body`, `digest`, and `new_issue_url`,
  then checks `confirm` against that `digest`. A validation or digest error
  returns at once without prompting or starting `gh`.
- When the client declares form elicitation, the server sends a confirmation
  form showing the repository, `title`, and full `body` with one boolean field
  `submit` (default `true`): `elicitation/create` before protocol `2026-07-28`,
  or `InputRequiredResult` under `confirm_feedback_submit` with a single-use
  `requestState` (`feedback-v1:<nonce>:<digest>`) from `2026-07-28`.
- Only an accept runs `fallow feedback --yes --confirm=<digest>`. A decline,
  cancel, timeout, or client error returns `submitted: false` and starts no
  `gh` process. Replaying a consumed `requestState` prompts again instead of
  creating a duplicate issue.
- When the client does not declare form elicitation, the server never starts
  `gh`. It returns `submitted: false`, `confirmation: "unsupported"`, and the
  prefilled `new_issue_url` for the user to open in a browser.
- Code Mode does not expose `feedback`.

## Dependency usage parameters

- `trace` with `kind = dependency` accepts `usage`, `specifiers`, `sites`, `limit`, `cursor`
  and `closure_depth`. `specifiers`, `limit` and `cursor` imply `sites`;
  `sites` and `closure_depth` imply `usage`. `usage: false` or
  `sites: false` alone sets nothing.
- With no usage parameter, the runner leaves
  `TraceDependencyOptions.usage` as `None`.
- With a usage parameter, `dependency_usage_query` builds the query with
  `DependencyUsageQuery::new`, which checks `limit` 1 to 500 and
  `closure_depth` 1 to 10 at run time.
- Code Mode deserializes `TraceDependencyParams` on the in-process route, so
  `traceDependency({ package_name, specifiers, sites })` needs no binding
  change. One page is one call inside the host-call cap.

## Finding-id queries

- `analyze` accepts `finding_ids`. The typed path passes them to
  `fallow_engine::programmatic::run_dead_code`. A query always runs the full dead-code family: `analyze_family` never
  routes it to the circular-dependency or boundary runner, because a missing id
  there says nothing about the other families. `fallow_engine::programmatic` refuses
  `finding_ids` on those runners with `FALLOW_UNSUPPORTED_OPTION`.
- The response carries `finding_id_query`. Read the contract in
  [CLI internals](cli-internals.md): a missing id is resolved only when
  `conclusive` is true.

## Rust route

`crates/mcp/src/tools/rust.rs` owns the Rust route. A Cargo root takes this
route if it has no JavaScript or TypeScript manifests or source files.
Without `root`, the server uses its current folder.

- The route builds the `cargo-fallow` arguments and runs the binary through
  `run_child`. The timeout, the cancellation, the output cap and the exit-code
  policy are the same as for the JavaScript route.
- The route passes the JSON of `cargo-fallow` through unchanged. The report has
  the shared contract fields and `language: "rust"`.
- The route fails closed. It serializes the parameters and rejects each set
  key that it does not map (`FALLOW_RUST_UNSUPPORTED_PARAMS`). `null` and
  `false` count as not set. A new parameter is so rejected until someone maps
  it.
- `analyze` with `kind = dead-code` runs `check --only deps --only visibility`.
  The kinds `duplication`, `health` and `architecture` run `dupes`, `complexity`
  and `boundaries`, respectively.
- `mutation` with `kind = plan` runs `mutants --list`, and `mutation` with `kind = inspect` runs
  `mutants --inspect <id> --no-build`. Without `paths` or `changed_since`, the
  plan covers the whole package, because `cargo-fallow` has no base-ref
  detection. Neither compiles or runs tests. A missing
  coverage map (`CARGO_FALLOW_NO_CACHED_MAP`) keeps the `help` of
  `cargo-fallow`, and the route adds that the command which builds the map runs
  the tests.
- `project` with `kind = info` gives `FALLOW_RUST_UNSUPPORTED_TOOL`. Code Mode gives the same
  code for a Rust `root`, for a Rust server folder, and for a host call on a
  Rust root, because its host calls build JavaScript arguments.
- On a root with both manifests, the routed tools keep the JavaScript route and
  add a root `warnings` entry that points to `cargo fallow`.
- `CARGO_FALLOW_BIN`, then a `cargo-fallow` binary next to `fallow-mcp`, then
  the `PATH` names the binary. A missing binary gives
  `FALLOW_RUST_BINARY_NOT_FOUND`.
- The [route contract](../../crates/mcp/tests/fixtures/cargo-fallow-contract.json)
  supplies the arguments, exit codes and required JSON fields for the offline tests.
  Replace each brace pair and its contents with one argument. For `{mode}`,
  use the value from `mode_map` for the requested MCP mode.
  For `--in-diff`, use a Git ref. For repeated `--file` arguments, use two
  paths in the package. Only `dupes` can exit 1 with these arguments, when
  the threshold gate fails.
  The inspect error has a separate entry because it returns an error document.
- In CI, the `Drift harness` job also runs `scripts/cargo-fallow-mcp-smoke.mjs`.
  The script checks the default arguments of each command except
  `mutants --inspect` against the minimum `cargo-fallow` release.
  Update the checksum in the script when you change `min_cargo_fallow`.

## Telemetry consent form

`crates/mcp/src/tools/telemetry_consent.rs` sends the one-time telemetry
consent form; `docs/telemetry.md` describes it for users. `call_tool` offers
it after each completed call, but each process starts at most one attempt,
and only on the `elicitation/create` route that `fix_confirm::confirm_route`
selects. The attempt runs on a detached task:

1. It waits until `call_telemetry::idle_for` reports 20 seconds with no
   running call.
2. It runs `fallow telemetry claim-prompt`. The CLI owns every rule (kill
   switches, CI, environment overrides, a recorded decision, the shared ask
   limit) and counts the ask under a create-new lock. The ask counts
   before the form goes out, so a lost form uses an ask; that fails safe.
3. It waits for 20 quiet seconds again, because a call can start while
   the claim runs.
4. It sends the form with no timeout and maps the answer: an explicit
   `true` runs `fallow telemetry enable`, a `false` or a decline runs
   `fallow telemetry disable`, and anything else records nothing.
5. After a change, it clears the cached telemetry state of
   `call_telemetry`, so the next call reads the new state.

The form never reaches the agent: no tool result, description or server
instruction names it.

## Execution and telemetry

The server runs offline analyses in process. `FALLOW_TIMEOUT_SECS`
controls response deadlines. Code Mode also enforces its snippet deadline.

A tool call stops for two reasons: its deadline passes, or the client
sends `notifications/cancelled`. rmcp reports a cancel only through the
request's token and keeps polling the handler, so the server's `call_tool`
runs every tool inside that token's scope
(`crates/mcp/src/tools/cancellation.rs`). The scope is a task-local value, not
a parameter, so a new tool gets the same behavior without a signature change.

- The subprocess route waits for the deadline, the cancel, or the process,
  whichever comes first. On a cancel it kills the owned process tree, as on a
  timeout.
- The typed route gives each call one cancellation flag, which goes into
  `AnalysisOptions::cancellation`. A timeout or a cancel sets it and the call
  returns at once. The stop is
  cooperative: the analysis ends at its next stage boundary. Until the worker
  ends, the call counts as abandoned, in the same count that Code Mode reads
  before it starts in-process work. The `audit` base worktree is removed on
  drop, so an early stop does not leave it behind.
- Code Mode runs each snippet in a snippet process: the server binary,
  started again with the internal `--code-mode-worker` flag
  (`crates/mcp/src/tools/code_mode_worker.rs`). The JS engine calls its
  interrupt handler between bytecode steps, not inside a native builtin, so
  one builtin call (for example `reverse` on an array-like object with a
  `length` of `2 ** 53 - 1`) can run for years. A thread cannot be stopped
  from outside, but a process can. The server kills the snippet process tree
  when `timeout_ms` plus a grace time of 2 seconds passes, or on a cancel, and
  answers with `code mode execution timed out` or the cancel error. A killed
  snippet has an empty `calls[]`.
- The first `code_execute` call starts the snippet process, so a server that
  never runs a snippet holds no extra process. After that, the server keeps
  one idle snippet process (`code_mode_worker_process.rs`). A snippet takes it
  and gives it back when it ends normally, also with a thrown error, so a
  normal snippet pays no process start and no process cleanup. Each snippet
  gets a new JS runtime, so no global survives into the next snippet. A
  killed process is replaced on a background thread.
- The allocator keeps the memory pages of a large snippet. The JS engine of
  the snippet process therefore uses a counting allocator
  (`code_mode_heap.rs`) that records the peak engine heap of each snippet.
  When that peak passes 16 MiB, half of the engine memory limit, the snippet
  process asks for its own replacement. A snippet that fills the engine memory
  passes it, whatever its error text (`out of memory` or `null`). The engine
  refuses an allocation over its limit before it calls the allocator, so a
  refused allocation counts nothing. The count covers only the engine heap,
  not the memory of the process: on Linux a new process starts with the peak
  memory of its parent in `ru_maxrss`, so a process-level peak would replace
  the process after each snippet.
- The snippet process first writes a `ready` line with its protocol version
  and the package version of its build, and each start line carries the same
  two values. Each side refuses a peer that does not match, with an error that
  says to restart the MCP server. A spawn that fails, for example because the
  binary file was removed, gives the same hint, and so does a new process that
  ends before its `ready` line. On macOS, for example, the kernel kills each
  new process of a signed binary that was written in place while it ran. The
  server does not compare the binary file itself: a reinstall of the same
  version touches or replaces the file, and its snippet process still matches.
  On Linux the server spawns `/proc/self/exe`, which stays the running binary.
- On a new snippet process, the server starts its deadline again when the
  `ready` line arrives, because the snippet process starts its own deadline
  when it reads the start line. A slow process start then does not take the
  time of the snippet, and the snippet can report its own timeout with its
  `calls[]` trace. The shift is at most one grace time of 2 seconds.
- A watchdog thread ends the snippet process when its parent process changes
  (Unix), or when one snippet runs 4 seconds past its `timeout_ms`. On Linux
  the process also sets `PR_SET_PDEATHSIG`. That signal follows the thread
  that started the process, so the server starts every snippet process on
  one long-lived thread. On Windows the job object of the process tree ends
  the process with the server.
- The server queues each line for a writer thread and does not wait for the
  write. Only the read of the next message ends at the deadline plus the
  grace time, or at a cancel. A process that stops reading holds only the
  writer thread, and the read reports a failed write.
- The snippet process starts no process and runs no analysis. It sends each
  host call and each `fallow.all` batch to the server as one line of JSON on
  its stdout and reads the result on its stdin. The host calls therefore run
  in the server process, with the warm parse store and the abandoned-call
  count of the server. The server also keeps its own `max_host_calls` budget
  and output cap for the snippet process.
- The server waits for the snippet process on a blocking thread, outside the
  task-local scope. `code_execute` therefore reads the request token before
  acquiring the shared concurrency permit and passes it to
  `run_code_mode_isolated_limited`. A cancel
  then acts at each place where the deadline acts. The server kills the
  snippet process. A subprocess host call kills its process tree in the
  `run_fallow_sync` poll loop. An in-process host call sets its cancellation
  flag and counts as abandoned, as on a timeout.

A cancelled call gets no response on the wire. rmcp removes the request from
its pool when `notifications/cancelled` arrives, and drops the response that
the handler returns later, as the MCP specification requires. The handler
still builds a `FALLOW_MCP_CANCELLED` result, but only tests that call a tool
directly see it. Only a timeout gives the client a structured error:
`FALLOW_MCP_SUBPROCESS_TIMEOUT` or `FALLOW_MCP_API_TIMEOUT`.

`fix_apply` writes project files, so a stop also claims the `WriteGate` of the
call. The first claim wins. When the stop wins, the run writes no file and
stages no more temp files. When the first write wins, the run writes every file
of the plan. The error message says which of the two happened. A call that the
server drops, for example at shutdown, stops in the same way.

### Tasks

The server advertises the tasks extension (`io.modelcontextprotocol/tasks`).
`crates/mcp/src/tasks.rs` decides which calls run as a task:

- The request itself must declare the extension in
  `_meta["io.modelcontextprotocol/clientCapabilities"].extensions`. The
  capabilities of `initialize` do not count. Any other request gets the
  synchronous result.
- The tool must be a task tool: `audit`, `mutation` with `kind = plan`,
  `similar_code` with `kind = find`, or `analyze` with type-aware analysis. A syntactic
  `analyze` ends in seconds, and a task adds a poll round trip. `analyze`
  runs type-aware analysis when `type_aware: true` requests it or when
  `FALLOW_TYPE_AWARE` or `typeAware.enabled` enables it in the absence of a
  parameter. Explicit `type_aware_projects` and `type_aware_require` require
  an enabled run. `fallow_engine::programmatic::layers_turn_on_type_aware`
  checks the environment and config. It can read the config file, so the server calls it
  on a blocking thread. The check never fetches a remote `extends`, so a
  config that needs one keeps the call synchronous. `type_aware: false` keeps
  the call synchronous too.
- On a 27,000-file TypeScript monorepo with 22 type-aware candidates,
  `dead-code` took 6.5 s, and `dead-code --type-aware` took 60 to 77 s with
  the `typescript-go` backend and 48 to 56 s with tsrs, under host load.

On a large repository `audit` and `mutation` with `kind = plan` can approach the 120 s
default deadline (`audit --base HEAD~30` took 96 s and `mutation --plan --all`
took 45 s on a 27,000-file TypeScript monorepo under host load).
`similar_code` with `kind = find` has a 15-minute window outside a task.

rmcp's `TaskManager` holds the tasks in the server process and answers
`tasks/get`, `tasks/update` and `tasks/cancel`. The task id is a UUID. The
task carries `createdAt`, `lastUpdatedAt`, `ttlMs`, `pollIntervalMs` and a
`statusMessage` with the tool name and the elapsed time.

- In a task the default deadline of every tool is 30 minutes
  (`TASK_DEFAULT_TIMEOUT_SECS`), because the client waits on polls, not on
  one request. `FALLOW_TIMEOUT_SECS` still sets the deadline.
- A call whose arguments do not parse stays synchronous, so the client gets
  the same invalid-params error as without the extension.
- `ttlMs` is the deadline plus one hour. rmcp fails a task that runs past
  `ttlMs` and keeps a finished task for one more `ttlMs`, so a result stays
  readable for at least an hour.
- `pollIntervalMs` is 2000 for `audit` and `mutation` with `kind = plan`, and 10000 for
  `similar_code` with `kind = find` and type-aware `analyze`.
- The work of a task gets its own cancellation token in the request scope
  above. `tasks/cancel` sets it, so a cancel acts as `notifications/cancelled`
  does. The task then settles as `cancelled`.
- Each task token is a child of one server token. When the client
  disconnects, rmcp cancels the tokens of the synchronous calls, and
  `serve_stdio` cancels the server token, then waits up to 5 seconds. A task
  therefore does not leave its subprocess running after the server stops.
- The work runs inside a task-local scope. `tasks::current_task()` gives a
  tool its `TaskContext`, for example to ask the client for input with
  `request_input`, which sets the task to `input_required`.

`crates/mcp/src/stdio.rs` wraps the rmcp stdio transport. The wrapper removes
each line that is not JSON before rmcp reads it, and answers it with one
JSON-RPC parse error (`-32700`). The session continues. The error has no `id`,
because the MCP schema does not permit `null` there. A blank line gets no
answer.

The store lives in memory. A client that resumes on a new server process gets
`-32602` (unknown task) for an old task id.

Each typed options builder starts from `typed_call` in `run_inputs.rs`. The
handler passes `EnvSnapshot::capture()` once per call. `typed_call` maps root,
config, remote extends, cache and threads through `shared_analysis_options`
in `api_runtime.rs`, places `FALLOW_CHANGED_SINCE` and `FALLOW_DIFF_FILE` by
the `EnvScope` of the tool, sets the cancellation flag, and gives the call
the MCP surface and the snapshot (`AnalysisOptions::host`). A tool sets only
its own fields on top.

`audit` and `audit` with `kind = decision-surface` get no `changed_since` from the environment
(`EnvScope::DiffOnly`). The API resolves their base ref from the run inputs
with `decide_audit_base` in `crates/engine/src/resolved_run/audit_base.rs`:
the `base` parameter, then `FALLOW_AUDIT_BASE`, then the detected base. The
CLI route uses the same order. Only when the audit detects no base does the
typed route use `FALLOW_CHANGED_SINCE`; the CLI route then fails.

`security` has the same scope: it takes a git ref only from its
`changed_since` parameter. The fix tools do not start from `typed_call`, so
`tools/fix.rs` places `FALLOW_DIFF_FILE` itself. It gives the parsed diff and
its text to the engine, because the approval of a preview contains a hash of
the text.

The `production` parameter goes into `production_override` as it is. The
resolver of `fallow-engine` decides the production mode of each analysis: the
parameter, then the `FALLOW_PRODUCTION*` variable of the analysis, then
`FALLOW_PRODUCTION`, then the config. The env policy of the engine
(`crates/engine/src/resolved_run/env_policy.rs`) decides for each command
whether the MCP surface reads the variables. The import-path and error
traces read them in the same order as the CLI. The `coverage` tool forwards
`production: false` to `coverage analyze` as `--no-production` for
`kind = cloud-context`. The `mutation` plan checks the parameter before the
variables and config for JavaScript and TypeScript projects. `audit` with
`kind = decision-surface` takes the production mode from the config. `audit` passes a
per-analysis parameter only when it is `true`, as the CLI flag can only turn
production mode on.

The parity matrix (`tests/fixtures/run-parity/cases/`) has one MCP row in
`tools/run_parity_tests.rs`. It builds the options of a case with the options
builder of the tool and resolves the run.

`fallow_engine::programmatic::run_combined` sets
`ComplexityOptions::config_activates_coverage_gaps` on its health section, so
enabling `untested-file` or `untested-export` reports gaps on the Code Mode
`combined` typed route, as on bare `fallow`. The typed combined envelope has
no `gate_outcomes`: the CLI builds that member. `tools/shared_settings.rs`
checks for each typed tool that the shared params reach the options,
`production: false` included. `tools/param_mapping_tests.rs` checks the other
params and the refusals.

The server installs one store of parsed modules for the process
(`crates/mcp/src/warm_session.rs`, `fallow_engine::warm_parse`). Each typed
call still builds a new session, which loads the config and discovers the
files again. The session then takes its modules from the store when the root,
the parse cache config hash, the ordered file list and each file fingerprint
match a kept parse. Any difference, including a file that was added or
removed, makes the session parse through the persisted cache, which parses the
changed files only. A fingerprint with no ctime (Windows) is never kept. A
kept fingerprint that is not three seconds older than the read of its parse
can belong to a same-length write in the same timestamp tick, so the session
reads that file and compares its content hash with the kept module. The
store never changes an answer:
`crates/mcp/tests/integration/warm_session.rs` compares the text of each typed
answer with and without the store.
`FALLOW_MCP_WARM_SESSION=0` turns the store off. The separate extensions do
not use this store.
Code Mode host calls with an API backing, such as `traceFile`, `traceExport`
and `projectInfo`, run in the server process and share the store.

A parse through the store always computes complexity. When a CLI `dead-code`
run wrote the persisted cache, its entries have no complexity. The first
typed call then parses each file from source, and the later calls take the
modules from the store.

The store limit is on memory, not on source size. Each kept file list holds
its own modules, so a full list and a production list of one project each
count in full. The store cannot measure the memory of the modules, so it makes
an estimate: 12 bytes for each source byte, plus the size of one module
struct for each file. On ten public projects, the heap of the parsed modules
was 4.4 to 10.5 times the source size. The default limit is 4 file lists and
512 MiB of estimated memory. A file list with an estimate over the limit is
not kept, so a project with more than about 40 MiB of source parses as
before.

CLI dispatch in `tools/mod.rs` tags the child with
`FALLOW_INTEGRATION_SURFACE=mcp` and `FALLOW_MCP_TOOL`. The CLI owns any
consented telemetry event. Keep tool names synchronized with the manifest
used to validate those tags.

A typed route starts no CLI child, so `call_tool` records it instead
(`crates/mcp/src/tools/call_telemetry.rs`). The dispatch in `tools/mod.rs`
marks each call that starts a CLI child, in a task-local value like the
cancellation token. A completed call without that mark gets one event from
the hidden `fallow telemetry record` command, with the same two tags. A call
that runs as an MCP task is recorded the same way when the task settles. The
CLI applies the consent rules, builds the event and spools it. For the
analysis tools, `crates/mcp/src/tools/call_counts.rs` reads one finding
count from the result and passes it as `--result-count`, so the event of the
in-process route has the same `findings_present` and `result_count_bucket`
as the event of the CLI route. The server copies the result text unless
the last known telemetry state is off, and it parses the text on the
detached task.

The server does this work on a detached task after the answer. It reads
`fallow telemetry status` at most once per ten minutes (one minute after a
failed read), and never when a kill switch holds an opt-out value. Calls
that end together share one status read. At most two `record` processes run
at once, each under a time limit. A `record` process inherits stderr only in
inspect mode. Every completed MCP tool call (in-process, signed extension, or
`code_execute` snippet) is recorded by `track_call` because signed extensions
(`fallow-coverage` and `fallow-connect feedback`) emit no workflow events of
their own. Failed calls pass their allowlisted `failure_reason` in
`FALLOW_MCP_FAILURE_REASON` and cap refusals (including caught Code Mode host
`output_limit` refusals) pass `FALLOW_MCP_TRUNCATED=1` (other successful calls
pass `0`); validation refusals, root-scope refusals, and retired v3 tool names
(mapped to their static v4 replacement) record through `track_call` as
`validation`. `code_execute` records one snippet event (`workflow: unknown`)
for its own outcome and truncation state; host calls inside a snippet emit no
separate events.

## Tool scoping

`crates/mcp/src/scope.rs` narrows the tool set of one server process at startup
through CLI flags or environment variables (for both `fallow-mcp` and
`fallow mcp-server`):

- `--read-only` or `FALLOW_MCP_READ_ONLY` (`1`/`true`) removes every tool whose
  manifest entry has `read_only: false` (`fix_apply` and `feedback`).
- `--toolsets <csv>` or `FALLOW_MCP_TOOLSETS` keeps only the named toolsets
  (`all`, `analysis`, `trace`, `fix`, `introspection`, `mutation`, `similar`,
  `coverage`, `composition`, `feedback`) and individual tool names. Toolset
  names take precedence over matching tool names (`trace` enables both
  `inspect` and `trace`). A CLI flag overrides its environment variable, and
  `--read-only` applies on top of `--toolsets`.
- Unknown arguments, unknown toolset names, invalid boolean values, or a
  combination that enables zero tools exit with code 2 before serving stdio.
- Disabled tools are removed from the tool router (`tools/list`), omitted from
  dynamically generated `instructions`, rejected in `call_tool` before root
  checks, and refused inside `code_execute` host calls in the server process.

## Lean response metadata

MCP tool responses and Code Mode host calls strip the static documentation
keys (`docs`, `field_definitions`, `metrics`, `rules`, and the documentation-only
`feature_flags` object) from `_meta` objects at the report root and nested
sub-reports (such as `dead_code`, `duplication`, `health`, `architecture`,
`security`, and `evidence.*.data`). When stripping leaves a `_meta` object
empty, the server omits `_meta` completely. Runtime metadata in `_meta`,
including `_meta.type_aware` and `_meta.telemetry`, stays intact. MCP callers
read rule and field documentation through `explain` and the `fallow://`
resources instead of repeating static prose on each call. CLI `--format json`
output keeps its self-documenting `_meta` unchanged.

## Verification

```bash
cargo test -p fallow-mcp
cargo test -p fallow-types
npm run generate:contracts:check
npm run verify:fast
```

Tool changes require a protocol-level test plus a real MCP invocation when the
execution path changes. Resource changes are covered by
`crates/mcp/src/server/tests/resources.rs` (catalogue, reader, errors) and the
spawned-binary `crates/mcp/tests/integration/resources.rs` (initialize,
`resources/list`, `resources/templates/list`, `resources/read`).
