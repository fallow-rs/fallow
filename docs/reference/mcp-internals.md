# MCP internals

Use this reference for MCP tool contracts, typed execution, CLI fallback, and
subprocess safety.

## Sources of truth

- `crates/types/src/mcp_manifest.rs` owns the tool inventory and shared
  metadata.
- `crates/mcp/src/server/mod.rs` registers the server and tool router.
- `crates/mcp/src/params.rs` owns request parameter types.
- `crates/mcp/src/tools/` owns tool-specific argument building and execution.
- `crates/mcp/src/tools/api_runtime.rs` runs supported tools through typed
  APIs.
- `crates/mcp/src/tools/fallback_policy.rs` makes CLI fallback explicit.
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
  (`roots/list`). A missing, `null` or empty `root` is the server working
  directory, as for the CLI. A client without the roots capability, or with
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
- An existing regular file at `save_baseline`, `save_regression_baseline` or
  `save_snapshot`, also behind a symlink, must be a file that fallow saves:
  `fallow_api::is_saved_baseline`, a `VitalSignsSnapshot`, or a regression
  baseline. An empty or unreadable file is refused.
- `FALLOW_MCP_ALLOW_ANY_ROOT=1` turns the root check off. The save-target
  check stays on.

The check confines the root. The CLI write guard
(`crates/cli/src/write_scope.rs`) then confines each write to that root, its
Git work tree, the CI workspace and the temp directories. A save path in one
of those shared directories can therefore lie outside the client roots.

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
  `fallow://explain/{issue_type}` template expansion. The logic lives in free
  functions because rmcp's `RequestContext` cannot be constructed in tests;
  the `ServerHandler` methods in `crates/mcp/src/server/mod.rs` are one-line
  delegators.
- `crates/mcp/src/tool_guides.rs` owns the authored note, summaries, and detail
  strings served by the `fallow://tools/{name}` guide template.
- Catalogue, explanation, task-matrix, and schema payloads use shared crates:
  `fallow_types::mcp_manifest`
  (tools), `fallow_api::explain` plus `fallow_types::issue_meta` (issue types,
  explain index, explain documents), `fallow_types::task_matrix` (task
  matrix), and `fallow_api::schemas` (config, plugin, and rule-pack JSON
  Schemas, plus zero-config rule severities). `fallow schema` reads the same
  sources, so the `mcp_resources`, `mcp_tools`, `issue_types`, and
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
  (`fallow config-schema`, `fallow plugin-schema`, `fallow rule-pack-schema`);
  the explain template is exactly the `fallow_explain` tool payload.
- A `fallow://tools/{name}` miss distinguishes its two causes. A registered
  tool with no long-form guide answers `code: "no_tool_guide"` with
  `registered_tool: true` (the `tools/list` description is the whole
  contract); a name that is not a fallow MCP tool answers
  `code: "unknown_tool"` with `registered_tool: false` (correct the name).
  Membership is tested against `MCP_TOOLS`, so a new tool inherits the split
  without a resources-side change.
- Unknown URIs and unknown issue types return a structured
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

- `crates/api/build/embed_skills.rs` embeds the skill files at build time.
  `fallow agent install` writes the same table to disk.
- `crates/mcp/src/skills.rs` answers `skills/list` and `skills/get`, and
  serves each file through `resources/read` at `skill://<name>/<path>`. Each
  manifest entry carries the SHA-256 digest and the byte size of the served
  bytes. The frontmatter keeps every field of `SKILL.md`.
- The server declares the extension only when the build embeds at least one
  skill and `FALLOW_MCP_SKILLS` does not turn it off. A crates.io source build
  has no skill trees, so it declares none.
- `fallow agent install` also writes the skills to disk. It then sets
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

- Prefer typed API execution. Use CLI subprocess fallback only where the policy
  explicitly allows it.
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
    server, up to 16 MiB. A call's `max_output_bytes` can only lower it.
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
    - The set of tools comes from a measurement on two public projects
      (excalidraw and cal.com). These tools passed 50,000 characters:
      `analyze`, `audit`, `check_architecture`, `check_changed`,
      `check_health`, `check_runtime_coverage`, `code_execute`,
      `find_dupes`, `fix_preview`, `get_blast_radius`,
      `get_cleanup_candidates`, `get_hot_paths`, `get_importance`,
      `get_token_blast_radius`, `impact_all`, `project_info`,
      `security_candidates` and `trace_file`.
    - The measurement of the runtime-coverage tools used the Istanbul
      coverage of the excalidraw test suite. Each tool returns the full
      health JSON: about 14 million characters. With `top: 20`, the result
      of `check_runtime_coverage` is 141,815 characters. `--top` cuts the
      findings, file scores, hotspots, large functions, targets and the
      runtime lists. Before the cut of `large_functions`, the 985 large
      functions of excalidraw made the result 257,106 characters. The
      opt-in sections `coverage_gaps`, `prop_drilling_chains` and the CSS
      styling findings have no `--top` cut. A default runtime-coverage call
      does not include them.
    - These tools stayed below it: `trace_dependency`, `trace_export`,
      `trace_clone`, `trace_import_path`, `feature_flags`, `list_boundaries`,
      `list_suppressions`, `decision_surface`, `recommend` and
      `mutation_plan`.
    - `crates/mcp/src/server/tests/tool_meta.rs` pins the set. Measure a tool
      on a large public project before you add it.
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
- Use JSON, quiet mode, and explanation metadata for CLI-backed analysis.
- A tool result is the analysis envelope plus the run's verdicts, never a
  prose prefix. `--quiet` removes the gate's stderr line and
  `cli_exit_body` converts exit 1 into a success, both deliberately, so
  `crates/mcp/src/tools/gate_verdicts.rs` restates what the envelope already
  decided as plain strings on the root `warnings` array: `baseline_staleness`,
  every `gate_outcomes` entry that reported `fail` or `warn`, and one
  aggregated entry when `workspace_diagnostics` carries `degrades_analysis`.
  It runs on every route that returns an envelope, the subprocess one in
  `captured_output_result`, Code Mode in `normalize_output`, and the typed one
  in `api_runtime::json_success`. The annotation is therefore route-complete;
  the envelopes are not. `fallow_api` publishes no `gate_outcomes` from
  `serialize_audit_programmatic_json`, `serialize_combined_programmatic_json` or
  `serialize_health_programmatic_json` (`crates/api/src/runtime_json.rs`), so a
  typed `audit` restates its diagnostics and its baseline and has no gate object
  to read. A tool whose gate the programmatic route cannot evaluate takes the
  CLI instead: `min_score` in the `health.rs` `requires_cli_fallback`, and
  `threshold` in `fallback_policy::duplication_needs_cli`. Without the
  `threshold` check, `find_dupes` with a failing `threshold` returned a
  clean-looking result, while the same call with a `group_by` beside it
  reported the gate. Audit's verdict is not routed that
  way, because every audit computes one and forcing the CLI would retire the
  typed route; its absence is stated in the server instructions instead.
  The lookup tables name each envelope
  shape's sites, because `audit` nests its diagnostics inside its `dead_code` /
  `duplication` / `complexity` sections and publishes one staleness object per
  loaded baseline, at `dead_code.baseline_staleness`,
  `duplication.baseline_staleness` and
  `complexity.summary.baseline_staleness`. The other commands publish their
  diagnostics at the root. `health` publishes its staleness object inside
  `summary`, and the combined run publishes one per section. It adds no verdict of
  its own and moves no existing member, a response with nothing to state is not
  re-serialized at all, and no result changes its `isError`: an exit-1 gate
  stays a success carrying findings and an exit-8 security gate stays an error
  that now names the gate. The tool results carry no `structured_content`: no
  tool declares an `output_schema` for one to validate against, and a
  verdict-only block would be a second shape with no manifest row and no drift
  test.
- No tool declares `outputSchema` or returns `structuredContent`. There are
  three reasons:
  - The `tools/list` cost is too high. The closure of `docs/output-schema.json`
    for one envelope is 345,072 bytes for the dead-code envelope, 367,970
    bytes for health and 593,707 bytes for audit. `tools/list` carries each
    `outputSchema`. The input schemas of all tools together are about 101,500
    bytes (`RECORDED_TOTAL_SCHEMA_BYTES` in
    `crates/mcp/src/server/tests/tool_descriptions.rs`).
  - The agent gets no new data. Claude Code shows the model the
    `structuredContent` and drops the text blocks when a result has both. The
    text block is already that JSON, so the wire size doubles for the same
    content.
  - No test checks the MCP result against the CLI schema. The MCP envelope
    adds keys that the CLI schema does not list (the root `warnings` array),
    and the MCP error bodies have their own shape (`ok`, `truncated`,
    `result_bytes`). A client that validates a result against a declared
    schema can reject such a result.
  Reopen this decision only with a per-tool schema small enough for the
  `tools/list` budget and a drift test that validates the MCP result of
  every route against it.
- Keep parameter names, defaults, license metadata, read-only status, and tool
  descriptions synchronized with the shared manifest.
- Every dead-code finding carries a `finding_id` (`dc1:<rule>:<hash>`).
  `run_engine_owned_dead_code_pipeline` stamps it once, before the filters,
  so the typed path and the CLI fallback return the same id. The `analyze`
  and `check_changed` descriptions name the field. They also say that an id
  that is absent from a scoped run, or from a run with other config, means
  unknown and not resolved. Drift invariant I10 checks the ids on both
  paths.
- `check_architecture` is the MCP surface of `fallow architecture`. It runs
  `fallow_api::run_architecture` and returns the `kind: "architecture"`
  envelope. A `baseline` or `group_by` call runs `fallow architecture` as a
  subprocess, because the typed runner takes no baseline path and does not
  group. The typed runner applies the `baselines.deadCode` config key.
  Code Mode exposes it as `checkArchitecture` on the subprocess path, like
  `analyze`. The `analyze` tool keeps the architecture findings in its
  `kind: "dead-code"` result. Drift invariant I2 compares the CLI,
  `fallow_api` and both MCP paths for this command.
- `mutation_plan` and `mutation_inspect` are the read-only halves of
  `fallow mutation`. `mutation_plan` calls `fallow_api::plan_mutation` in
  process and serializes with
  `fallow_output::serialize_mutation_plan_json_output`, so its envelope is the
  `fallow mutation --plan` JSON, with `kind: "mutation-plan"`. Its
  `max_mutants`, `mutants_per_line` and `function_scope` params map to the
  CLI flags of the same name, and an omitted param falls back to the
  `mutation.mutantsPerLine` and `mutation.functionScope` config keys.
  `mutation_inspect` runs `fallow mutation inspect <id> [--report <file>]` as
  a subprocess. A relative `report` resolves against `root`, and outer
  whitespace is trimmed. Without `report`, the CLI reads
  `<cache dir>/mutation/last-report.json`, and `root`, `config` and
  `allow_remote_extends` select that cache directory. A plan document is a
  valid `report` input. `mutation_tasks` runs
  `fallow mutation tasks [--report <file>]` as a subprocess, with the same
  `report`, `root`, `config` and `allow_remote_extends` rules. It refuses a
  plan document, and it refuses a Rust root with
  `FALLOW_RUST_UNSUPPORTED_TOOL`. After a `--record-args values` run, a task
  packet can have `witness` with the cached input and the result of each
  side; the CLI joins them, so the tool stays thin. `mutation_inspect` and
  `mutation_tasks` forward `mutants` as `--mutants <file>`, with the path
  rule of `report`: the authored mutants document gives the code of an
  authored mutant. No MCP tool runs
  mutants in version 1: a run executes the tests of the project, so the agent
  host decides it through the CLI. The descriptions name `fallow mutation`
  for that reason. Code Mode refuses the three tools and names the
  standalone tools.
- The `analyze` description keeps the routing summary and the `finding_id`
  contract. The `fallow://tools/analyze` guide (`crates/mcp/src/tool_guides.rs`)
  holds the per-flag prose: the `boundary_violations` alias, the `group_by`
  modes and the `next_steps[]` dispatch rule. The description names the
  guide, and `crates/mcp/src/server/tests/resources.rs` checks both sides.
- A tool that can write a file declares `read_only_hint = false`. `fix_apply`
  changes source and declares `destructive_hint = true`. `analyze`,
  `check_changed`, `find_dupes` and `check_health` write only a baseline,
  regression baseline or snapshot file when the caller asks. They declare
  `destructive_hint = false` explicitly, because MCP defaults `destructiveHint`
  to true when `readOnlyHint` is false. They declare no idempotent hint,
  because a `save_snapshot` call with no path writes a new file on each call.
  `code_execute` stays read-only, so it refuses `save_baseline`,
  `save_regression_baseline` and `save_snapshot` before dispatch and names
  the standalone tool that declares the write.
- The manifest row of each tool (`crates/types/src/mcp_manifest.rs`) carries
  `read_only` and `modifies_source`. `read_only` follows `read_only_hint`, and
  `modifies_source` follows `destructive_hint`. Thus `modifies_source` is
  `true` only for `fix_apply`. `crates/mcp/src/server/tests/manifest_sync.rs`
  checks both pairs against the live annotations.
- `tools/list` is budgeted on both of its channels, because every byte of it is
  resident in every agent session that connects whether or not the tool is ever
  called. `crates/mcp/src/server/tests/tool_descriptions.rs` ratchets the total
  `description` bytes and, separately, the total serialized `input_schema`
  bytes. A parameter doc comment is wire text: schemars renders it into the
  schema's `description`, so it spends the schema budget the same way prose
  spends the description one. Both ratchets re-pin downward within the same
  tolerance, sized as a small multiple of the per-tool one, so a real reduction
  is banked in the change that made it instead of becoming silent budget.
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
- The Code Mode allowlist lives in `fallow_types::mcp_manifest`: a tool is
  reachable from `code_execute` exactly when its `McpToolInfo` row carries a
  `code_mode_alias`, and `CODE_MODE_ONLY_TOOLS` holds the few host helpers with
  no standalone tool. The sandbox bindings, the `fallow schema` `mcp_tools`
  rows, and the `fallow://tools` resource are all projections of that field, so
  an agent on those surfaces reads reachability from data instead of the
  `code_execute` description. The generated skill reference
  (`npm/fallow/skills/fallow/references/mcp.md`) does not carry the column; an
  agent reading only that file still has to read the description.
  Drift tests bind the manifest to the `CodeModeTool` enum in both directions.
- Each Code Mode host call has exactly one backing, `CodeModeBacking::Api` or
  `CodeModeBacking::Subprocess`, derived from the single `api_route` match that
  also performs the dispatch, so no tool can be listed as in-process without a
  route. `fallow-api` cancellation is cooperative: a deadline or a client cancel sets the call's
  token and the analysis stops at its next pipeline stage boundary, or inside
  the per-file parse loop, which is the one place work stops per item. That has
  no upper bound, because duplication detection and the dead-code detectors
  hold no check once entered and are each seconds of work on a large
  repository. So the whole-project analyses (`analyze`, `find_dupes`,
  `check_health`, `audit`) still take the killable subprocess even though a
  typed route exists for them: killing the child is the only stop `timeout_ms`
  can promise. `check_health` also builds its own session below the API
  options, so the token would not reach it, and `audit` runs a second analysis
  in a temporary base worktree whose cleanup under cancellation is unexamined.
  An in-process call that does outlive `timeout_ms` is counted as abandoned,
  and while abandoned work is still winding down later host calls fall back to
  the subprocess, which bounds how much orphaned analysis a long-lived server
  can accumulate. The direct tools count into the same total, so Code Mode
  also falls back while a direct typed call that timed out or was cancelled
  still winds down.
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
  thread, because `fallow-api` stops only cooperatively and two concurrent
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
- The `audit` and `check_health` typed routes resolve Istanbul coverage
  through `fallow_api::coverage::resolve_coverage_inputs` with the CLI's
  precedence (tool parameter, then `FALLOW_COVERAGE` / `FALLOW_COVERAGE_ROOT`,
  then `health.coverage` / `health.coverageRoot`). `tools/api_runtime.rs`
  reads the env vars once at the adapter boundary
  (`resolve_typed_coverage_inputs` takes the layer as `None` on every
  production call and injects it only in tests) and loads the config's
  `health` section through `fallow_api::load_health_config` only when a higher
  layer leaves an input unset, so a typed call and its CLI fallback score CRAP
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
  precedence: a `gate`, `worsened`, `fail_on_warnings` or `css_deep`
  parameter wins, then `audit.gate`, `audit.worsened`,
  `audit.failOnWarnings`, `audit.css` and `audit.cssDeep`, then the
  defaults. A `gate_test_files` parameter wins over `audit.gateTestFiles`
  in the same way. An invalid `worsened` value takes the CLI route, so the CLI
  reports the error, as for `gate`. `css: false` turns
  styling off, as `--no-css` does, but `css: true` cannot override
  `audit.css: false`, because the CLI has no flag for that. `fallow_api::run_audit` resolves the
  section after it loads the config, so an unset `AuditOptions` field means
  "use the config". The typed runners apply the baseline keys as the CLI
  does. `fallow_engine::baseline::effective_baseline` picks each file with the
  CLI precedence: the dead-code, circular-dependency, boundary, architecture,
  health, duplication and combined runners read the top-level `baselines`
  section, and the audit head pass also reads the `audit.*Baseline` keys after
  it. The audit base pass applies no baseline. The entry point records the
  files on its `ProgrammaticAnalysisContext`, and each analysis reads its file
  from there, so the shared-session paths of combined and audit apply them
  too. A key that names a missing file fails with
  `FALLOW_CONFIG_BASELINE_MISSING`. The `no_baseline` parameter of `analyze`,
  `check_health`, `find_dupes`, `check_architecture`, `audit`,
  `check_changed` and the code-mode `combined` call sets
  `AnalysisOptions::no_baseline` on the typed route and passes
  `--no-baseline` on the CLI route. The
  drift case `i5_audit_config_section_agrees_across_surfaces` holds both
  routes to the CLI result.
- The typed routes run type-aware analysis only when the caller sets
  `AnalysisOptions.type_aware`. The CLI also turns it on from
  `FALLOW_TYPE_AWARE`, `audit.typeAware` (audit only) and
  `typeAware.enabled`, with that precedence. `fallow_api` therefore refuses a
  run that these layers make type-aware with
  `FALLOW_TYPE_AWARE_CONFIG_UNSUPPORTED`: `run_dead_code`,
  `run_circular_dependencies`, `run_boundary_violations`, `run_audit`,
  `run_combined` when its dead-code or health section runs, and `run_health`
  when no section and no `css` is selected (the CLI adds type coupling only
  then). `api_runtime::typed_error_needs_cli` reads the code, and `analyze`,
  `check_changed`, `check_health`, `audit` and the Code Mode `combined` and
  `checkChanged` routes run the CLI instead. `TypeAwareOptions.enabled` is
  an `Option<bool>`, like the `--type-aware` and `--no-type-aware` flags: a
  set value wins over the environment and the config, so `Some(false)` runs
  syntactic without a refusal. The `type_aware: false` parameter passes
  `Some(false)` to the typed route and `--no-type-aware` to the CLI fallback.
  `run_trace_export` refuses every type-aware request, the `Some(true)`
  option included: `fallow dead-code --trace` then adds semantic evidence
  and its completeness exit, which the typed trace cannot. The
  `trace_export` tool and the Code Mode `traceExport` route run the CLI on
  that code. The drift case `type_aware_config_agrees_across_surfaces` holds
  the MCP envelope to the `_meta.type_aware` of the CLI, and the
  `trace_export` answer to the CLI trace.
- `trace_symbol` and `symbol_impact` expose exact TypeScript evidence for
  Fallow-owned project questions. They do not expose compiler diagnostics or
  typed lint findings.

## Fix confirmation

`fix_apply` asks the user to confirm before it writes when the client
declares form elicitation (`elicitation.form`, or a bare `elicitation: {}`).
A client with only `elicitation.url`, or with no elicitation, gets the
unconfirmed apply. `crates/mcp/src/tools/fix_confirm.rs` holds the logic, and
`crates/mcp/src/server/tests/fix_confirmation.rs` drives both routes over
JSON-RPC.

- The server runs the dry run first. An empty plan applies without a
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

## Dependency usage parameters

- `trace_dependency` accepts `usage`, `specifiers`, `sites`, `limit`, `cursor`
  and `closure_depth`. `specifiers`, `limit` and `cursor` imply `sites`;
  `sites` and `closure_depth` imply `usage`. `usage: false` or
  `sites: false` alone sets nothing.
- With no usage parameter, the typed path leaves
  `TraceDependencyOptions.usage` as `None` and the CLI fallback keeps
  `dead-code --trace-dependency <pkg>`. The response is byte-identical to the
  response before these parameters existed.
- With a usage parameter, `dependency_usage_query` builds the query with
  `DependencyUsageQuery::new`, which checks `limit` 1 to 500 and
  `closure_depth` 1 to 10 at run time. The CLI fallback
  (`build_trace_dependency_args`) then emits
  `trace --dependency <pkg> [--specifier NAME]... [--sites --limit N
  [--cursor TOKEN]] [--callers --depth N]` plus the same `push_scope` flags.
- Code Mode deserializes `TraceDependencyParams` on the in-process route, so
  `traceDependency({ package_name, specifiers, sites })` needs no binding
  change. One page is one call inside the host-call cap.

## Finding-id queries

- `analyze` accepts `finding_ids`. The typed path passes them to
  `fallow_api::run_dead_code`; the CLI fallback passes one `--finding-id` per
  id. A query always runs the full dead-code family: `analyze_family` never
  routes it to the circular-dependency or boundary runner, because a missing id
  there says nothing about the other families. `fallow_api` refuses
  `finding_ids` on those runners with `FALLOW_UNSUPPORTED_OPTION`.
- The response carries `finding_id_query`. Read the contract in
  [CLI internals](cli-internals.md): a missing id is resolved only when
  `conclusive` is true.

## Rust route

`crates/mcp/src/tools/rust.rs` owns the Rust route. A root with a `Cargo.toml`
and no `package.json` takes it. Without `root`, the server folder decides.

- The route builds the `cargo-fallow` arguments and runs the binary through
  `run_tool`. The timeout, the cancellation, the output cap and the exit-code
  policy are the same as for the JavaScript route.
- The route passes the JSON of `cargo-fallow` through unchanged. The report has
  the shared contract fields and `language: "rust"`.
- The route fails closed. It serializes the parameters and rejects each set
  key that it does not map (`FALLOW_RUST_UNSUPPORTED_PARAMS`). `null` and
  `false` count as not set. A new parameter is so rejected until someone maps
  it.
- `analyze` runs `check --only deps --only visibility`. `find_dupes`,
  `check_health` and `check_architecture` run `dupes`, `complexity` and
  `boundaries`.
- `mutation_plan` runs `mutants --list`, and `mutation_inspect` runs
  `mutants --inspect <id> --no-build`. Without `paths` or `changed_since`, the
  plan covers the whole package, because `cargo-fallow` has no base-ref
  detection. Neither compiles or runs tests. A missing
  coverage map (`CARGO_FALLOW_NO_CACHED_MAP`) keeps the `help` of
  `cargo-fallow`, and the route adds that the command which builds the map runs
  the tests.
- `project_info` gives `FALLOW_RUST_UNSUPPORTED_TOOL`. Code Mode gives the same
  code for a Rust `root`, for a Rust server folder, and for a host call on a
  Rust root, because its host calls build JavaScript arguments.
- On a root with both manifests, the routed tools keep the JavaScript route and
  add a root `warnings` entry that points to `cargo fallow`.
- `CARGO_FALLOW_BIN`, then a `cargo-fallow` binary next to `fallow-mcp`, then
  the `PATH` names the binary. A missing binary gives
  `FALLOW_RUST_BINARY_NOT_FOUND`.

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

The standalone tools choose typed execution or an explicit CLI fallback; the
server is not universally a subprocess wrapper. The Code Mode backing policy
above is a separate timeout boundary. `FALLOW_BIN` selects the CLI for routes
that need it, and `FALLOW_TIMEOUT_SECS` controls response deadlines.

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
  `spawn_blocking` and passes it to `execute_code_mode_isolated`. A cancel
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

### Tasks

The server advertises the tasks extension (`io.modelcontextprotocol/tasks`).
`crates/mcp/src/tasks.rs` decides which calls run as a task:

- The request itself must declare the extension in
  `_meta["io.modelcontextprotocol/clientCapabilities"].extensions`. The
  capabilities of `initialize` do not count. Any other request gets the
  synchronous result.
- The tool must be a task tool: `audit`, `mutation_plan`,
  `find_similar_code`, or `analyze` with type-aware analysis. A syntactic
  `analyze` ends in seconds, and a task adds a poll round trip. `analyze`
  runs type-aware analysis when a parameter asks for it (`type_aware: true`,
  `type_aware_projects` or `type_aware_require`), or when `FALLOW_TYPE_AWARE`
  or `typeAware.enabled` turns it on and the parameters leave the choice
  open. `fallow_api::layers_turn_on_type_aware` decides the second case with
  the precedence of the typed runners, which refuse that run and fall back
  to the type-aware CLI. It can read the config file, so the server calls it
  on a blocking thread. The check never fetches a remote `extends`, so a
  config that needs one keeps the call synchronous. `type_aware: false` keeps
  the call synchronous too.
- On a 27,000-file TypeScript monorepo with 22 type-aware candidates,
  `dead-code` took 6.5 s, and `dead-code --type-aware` took 60 to 77 s with
  the `typescript-go` backend and 48 to 56 s with tsrs, under host load.

On a large repository `audit` and `mutation_plan` can approach the 120 s
default deadline (`audit --base HEAD~30` took 96 s and `mutation --plan --all`
took 45 s on a 27,000-file TypeScript monorepo under host load).
`find_similar_code` has a 15-minute window outside a task.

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
- `pollIntervalMs` is 2000 for `audit` and `mutation_plan`, and 10000 for
  `find_similar_code` and type-aware `analyze`.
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

The store lives in memory. A client that resumes on a new server process gets
`-32602` (unknown task) for an old task id.

Each typed options builder starts from `typed_call` in `run_inputs.rs`. The
handler passes `EnvSnapshot::capture()` once per call. `typed_call` maps root,
config, remote extends, cache and threads through `shared_analysis_options`
in `api_runtime.rs`, places `FALLOW_CHANGED_SINCE` and `FALLOW_DIFF_FILE` by
the `EnvScope` of the tool, sets the cancellation flag, and gives the call
the MCP surface and the snapshot (`AnalysisOptions::host`). A tool sets only
its own fields on top.

`audit` and `decision_surface` get no `changed_since` from the environment
(`EnvScope::AuditBase`). The API resolves their base ref from the run inputs
with `decide_audit_base` in `crates/engine/src/resolved_run/audit_base.rs`:
the `base` parameter, then `FALLOW_AUDIT_BASE`, then the detected base. The
CLI route uses the same order. Only when the audit detects no base does the
typed route use `FALLOW_CHANGED_SINCE`; the CLI route then fails.

The `production` parameter goes into `production_override` as it is. The
resolver of `fallow-api` decides the production mode of each analysis: the
parameter, then the `FALLOW_PRODUCTION*` variable of the analysis, then
`FALLOW_PRODUCTION`, then the config. The env policy of the engine
(`crates/engine/src/resolved_run/env_policy.rs`) decides for each command
whether the MCP surface reads the variables. `trace_import_path` and
`trace_error` read no variable, because `fallow trace --path` and `fallow
trace-error` read none. `decision_surface` and `mutation_plan` take the
production mode from the config. `audit` passes a
per-analysis parameter only when it is `true`, as the CLI flag can only turn
production mode on.

The parity matrix (`tests/fixtures/run-parity/cases/`) has two MCP rows in
`tools/run_parity_tests.rs`. The typed row builds the options of a case with
the options builder of the tool and resolves the run. The CLI route row
compares the argv of the CLI route with the `cli.argv` of the case.

`fallow_api::run_combined` sets
`ComplexityOptions::config_activates_coverage_gaps` on its health section, so
an enabled `coverage-gaps` rule reports coverage gaps on the Code Mode
`combined` typed route, as on bare `fallow`. The typed combined envelope has
no `gate_outcomes`: the CLI builds that member. A tool with
both routes has a parity test (`tools/route_parity.rs`) that builds the argv
and the typed options from the same params and compares the shared settings,
`production` included: `false` is `--no-production` on the CLI route.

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
`FALLOW_MCP_WARM_SESSION=0` turns the store off. CLI subprocess calls and
subprocess-backed Code Mode calls run in their own process and do not use it.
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
inspect mode. Failed in-process calls pass their allowlisted `failure_reason`
in `FALLOW_MCP_FAILURE_REASON` and cap refusals pass `FALLOW_MCP_TRUNCATED=1`
(successful in-process calls pass `0`); root-scope refusals are recorded
through `track_call` as `validation`. `code_execute` records one snippet
event (`workflow: unknown`) for its own outcome and truncation state, while
any CLI host call spawned inside the snippet still records its own event
under its analysis workflow.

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
