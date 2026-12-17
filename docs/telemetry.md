# Telemetry

Fallow's product telemetry is opt-in and off by default. It collects coarse usage data for agent, CI, JSON, MCP, and editor workflows.

Fallow does not collect repository names, file paths, package names, dependency names, workspace names, source code, config values, environment variable names or values, raw command lines, raw errors, or stack traces.

To keep telemetry off everywhere, set `FALLOW_TELEMETRY_DISABLED=1` or `DO_NOT_TRACK=1`. Both switches accept any value except empty, `0`, `false`, `no` or `off`, so `DO_NOT_TRACK=yes` also works.

## Commands

```bash
fallow telemetry status
fallow telemetry enable
fallow telemetry disable
fallow telemetry inspect --example
```

Inspect the exact payload for a real command without sending it:

```bash
FALLOW_TELEMETRY=inspect fallow audit --format json --quiet
```

`FALLOW_TELEMETRY_DEBUG=1` forces inspect mode and outranks `FALLOW_TELEMETRY`.

## Environment Controls

Precedence:

```text
DO_NOT_TRACK / FALLOW_TELEMETRY_DISABLED   (admin/fleet kill switch)
> FALLOW_TELEMETRY_DEBUG                     (forces inspect mode)
> FALLOW_TELEMETRY                           (per-shell override)
> CI: off unless FALLOW_TELEMETRY is set
> user telemetry config
> default: off
```

Disable telemetry globally in CI or managed environments:

```bash
export FALLOW_TELEMETRY_DISABLED=1
```

Or use the conventional disable flag:

```bash
export DO_NOT_TRACK=1
```

Enable explicitly in CI:

```bash
export FALLOW_TELEMETRY=on
```

CI telemetry is off unless it is explicitly enabled in that CI environment. A developer's local `fallow telemetry enable` does not silently enable organization CI telemetry.

Agents and wrappers can identify their integration with one normalized allowlisted value:

```bash
export FALLOW_AGENT_SOURCE=codex
```

For Grok Build (formerly Cursor), set `FALLOW_AGENT_SOURCE` to `grok`, `grok_build`, `grok-build`, or `cursor`. All four values send `cursor`. Fallow also recognizes `CURSOR`, `CURSOR_AGENT`, `GROK_SESSION_ID`, `GROK_HOOK_EVENT`, and `GROK_WORKSPACE_ROOT`. Neither `GROK` nor `GROK_API_KEY` identifies the agent.

Accepted values are `codex`, `claude_code`, `cursor`, `copilot`, `opencode`, `aider`, `roo`, `windsurf`, `gemini`, `cline`, `continue`, `zed`, `goose`, `other_known`, `unknown`, and `none`. Hyphen aliases such as `claude-code` and CLI aliases such as `gemini_cli` / `antigravity` (both map to `gemini`) are normalized. Unrecognized values are ignored rather than uploaded.

## What Is Collected

V2 events are workflow-level and coarse:

```json
{
  "schema_version": 2,
  "event": "workflow_completed",
  "fallow_version": "2.85.0",
  "workflow": "audit",
  "integration_surface": "mcp",
  "invocation_context": "agent",
  "agent_source": "codex",
  "output_format": "json",
  "quiet": true,
  "ci": false,
  "tty": false,
  "os": "linux",
  "arch": "x86_64",
  "duration_bucket_ms": "500-2000",
  "outcome": "issues_found",
  "exit_code_bucket": "1",
  "run_scope": "changed_only",
  "config_shape": "custom_rules",
  "output_destination": "stdout",
  "analysis_mode": "static",
  "audit_mode": "gate",
  "file_count_bucket": "500-1999",
  "function_count_bucket": "1000-9999",
  "avg_fan_out_bucket": "1-2",
  "findings_present": true,
  "result_count_bucket": "1-9",
  "report_truncated": true,
  "truncation_reason": "comment_limit",
  "cache_state": "warm",
  "mcp_tool": "code_execute",
  "has_parent_run": true,
  "run_role": "followup",
  "followup_kind": "audit"
}
```

`agent_source`, `failure_reason`, `run_scope`, `config_shape`, `output_destination`, `analysis_mode`, `audit_mode`, `file_count_bucket`, `function_count_bucket`, `avg_fan_out_bucket`, `findings_present`, `result_count_bucket`, `report_truncated`, `truncation_reason`, `cache_state`, and `mcp_tool` are optional. `agent_source` appears only on agent-driven runs. `failure_reason` appears only on failed workflow events and uses one of `validation`, `unsupported_format`, `config`, `analysis`, `diff`, `network`, `auth`, `gate`, `signal`, or `unknown`. `run_scope`, `config_shape`, `output_destination`, and `analysis_mode` appear on workflow events and use fixed coarse buckets only. `audit_mode` appears only on the `audit` workflow. The scale buckets appear only when a workflow already computed the relevant counts cheaply. `avg_fan_out_bucket` appears only when the workflow already retained a module graph and can derive the bucket from existing graph counts. `findings_present` and `result_count_bucket` are omitted by commands that run no analysis (and by older binaries). `report_truncated` appears on report, comment, and in-process MCP output paths that enforce a size limit, and `truncation_reason` appears only when truncation happened. `cache_state` appears on combined `code_quality_review` runs and is one of `cold`, `warm`, `partial`, or `unknown`; `unknown` covers disabled cache or missing cache signal. `mcp_tool` appears only when a run came through the MCP server. `has_parent_run`, `run_role`, and `followup_kind` are always safe, allowlisted values and never include the raw parent-run token. All are omitted otherwise.

Field purposes:

| Field | Purpose |
| --- | --- |
| `workflow` | Prioritize the audit, dead-code, architecture, health, duplication, CI, runtime-coverage setup, impact, security, fix, explain, project-inventory, setup, and license workflows. Project-inventory, setup, and license are coarse buckets and do not expose raw commands, config values, repository identifiers, or license identifiers. |
| `integration_surface` | Understand whether Fallow is used through human CLI, CLI JSON, MCP, CI, editor, or programmatic surfaces. |
| `invocation_context` | Separate human, CI, editor, and agent-driven use without uploading detection evidence. |
| `agent_source` | Improve compatibility with specific agent integrations using a documented allowlist. |
| `output_format` / `quiet` | Protect the output contracts that users and agents rely on most. |
| `duration_bucket_ms` | Find slow workflow classes without collecting exact timings. |
| `outcome` / `exit_code_bucket` | Measure clean runs, findings, and failures without uploading raw error text. |
| `failure_reason` | Group failed workflows by a fixed privacy-safe allowlist; unknown stays `unknown` instead of parsing raw error text. |
| `run_scope` | Classify the run as `full_project`, `changed_only`, `workspace_scoped`, `file_scoped`, or `unknown` without uploading file, workspace, branch, or ref names. |
| `config_shape` | Classify configuration as `default`, `custom_config`, `custom_rules`, `plugins_enabled`, or `unknown` without uploading config paths, rule names, plugin names, or values. |
| `output_destination` | Classify the report sink as `stdout`, `file`, `ci_comment`, or `unknown` without uploading destination paths, URLs, or integration identifiers. |
| `analysis_mode` | Classify analysis as `static`, `runtime_coverage`, `production_coverage`, `security`, `similar_code`, `fix`, or `unknown` without uploading raw command lines, model inputs, or artifact paths. |
| `audit_mode` | Tell the entry points of the `audit` workflow apart. The value is `gate` (`fallow audit`), `brief` (`fallow audit --brief` or `fallow review`), `walkthrough_guide` (`--walkthrough-guide`), `walkthrough` (`--walkthrough`), `walkthrough_validate` (`--walkthrough-file`), or `decision_surface` (`fallow decision-surface`). The value comes from the parsed command. It never holds a path, a flag value, or a command line. |
| `file_count_bucket` | Segment slow runs by coarse analyzed-file scale (`0-99`, `100-499`, `500-1999`, `2000+`, or `unknown`) without uploading exact counts. Combined and audit workflows keep the largest bucket reported by their sub-analyses. |
| `function_count_bucket` | Segment slow runs by coarse analyzed-function scale (`0-999`, `1000-9999`, `10000+`, or `unknown`) without uploading exact counts. The field is omitted when no cheap function count is available. |
| `avg_fan_out_bucket` | Segment slow runs by coarse average fan-out (`0`, `<1`, `1-2`, `3+`, or `unknown`) when a workflow already retained a module graph. The bucket is derived from existing module and edge counts only, with no dependency traversal, graph diameter, depth, or coupling analysis added for telemetry. |
| `findings_present` | Whether the analysis surfaced any findings, decoupled from the exit-code gate (so informational analyses like default-config `dupes`, which never exit non-zero, are still measurable). On the combined and audit workflows it is an OR across the sub-analyses; per-analysis find-rate is answerable on the standalone `dead_code`, `architecture`, `dupes`, `health`, and `security` workflows. |
| `result_count_bucket` | Coarse result volume, one of `0`, `1-9`, `10-99`, `100+`, or `unknown`. Exact counts, paths, finding names, rule ids, and snippets are never uploaded. |
| `report_truncated` / `truncation_reason` | Whether a report, comment, or in-process MCP output path hit a size limit and why. Reasons are `comment_limit`, `max_items`, `size_limit`, or `unknown`. |
| `cache_state` | Segment combined code-quality review durations into cold, warm, partial, or unknown cache states without uploading cache paths, cache directories, raw counts, or exact timings. |
| `mcp_tool` | Attribute MCP usage to a specific tool, from a fixed allowlist of tool names. |
| `has_parent_run` | Segment explicit follow-up runs without exposing the parent-run token. |
| `run_role` | Separate root runs, follow-up runs, and unknown parent-run state using the allowlist `root`, `followup`, `unknown`. |
| `followup_kind` | Classify follow-up runs with the allowlist `audit`, `security`, `health`, `check`, `dupes`, `fix`, `explain`, `unknown`. |

## Integration surfaces

The MCP server runs most analysis tools in its own process through `fallow-api`, and runs the CLI for the other tools. The events of a tool call have `integration_surface: mcp` and the tool name in `mcp_tool`:

- A call that runs the CLI gets one event from each CLI run. Most of these calls run the CLI once. `fix_apply` runs it for the preview and for the apply, so it gives more than one event. The server tags each CLI process with the `FALLOW_INTEGRATION_SURFACE` and `FALLOW_MCP_TOOL` environment variables.
- A call that runs only in the server process gets one event from the hidden `fallow telemetry record` command. The server runs that command after it answers the call, with the same two tags. A call that runs as an MCP task gets its event when the task settles, and root-scope refusals record an event with `failure_reason: validation`. The command applies the same consent rules as every other run and builds the event in the CLI. The event has the workflow of the tool, the duration bucket, and the outcome `success` or `failed`. Failed in-process calls map structured error codes, exit codes, and MCP invalid-parameter errors to the allowlisted `failure_reason` without reading error prose. Successful in-process calls set `report_truncated: false`; typed-route over-limit refusals (`FALLOW_MCP_SUBPROCESS_OUTPUT_LIMIT`) and Code Mode `max_output_bytes` refusals set `report_truncated: true` and `truncation_reason: size_limit`. Over-limit refusals on the CLI fallback route happen after the child CLI process already emitted its event and are not re-recorded. For `analyze`, `check_changed`, `check_architecture`, `find_dupes`, `check_health` and `audit`, the event also has `findings_present` and `result_count_bucket`. The server reads one count from the result, the same count that the matching CLI command notes, and passes only that number to the command. When the server knows that telemetry is off, it does not read the result. A `check_health` result whose only findings are coverage gaps has no count, because the CLI does not know that count either. The `audit` tool has no brief option, so its event has `audit_mode: gate`. The `decision_surface` tool event has `audit_mode: decision_surface`. In-process events have no scale fields.

All this work happens after the answer, so telemetry never delays a tool call. The server runs `fallow telemetry record` only while `fallow telemetry status` reports `on` or `inspect`. It reads that state at most once every ten minutes. When `DO_NOT_TRACK` or `FALLOW_TELEMETRY_DISABLED` holds an opt-out value, it reads nothing and runs nothing. With telemetry off, the server starts no `record` process.

Code Mode snippets record one `mcp_tool: code_execute` event (`workflow: unknown`) for the snippet outcome and truncation state. Any CLI host call that a snippet spawns also records its own event with its analysis workflow and `mcp_tool: code_execute`, not free-form code text or nested helper names. In-process host calls inside a snippet emit no separate events. `FALLOW_MCP_TOOL` is validated CLI-side against a fixed allowlist of tool names; any other value is dropped.

The LSP server, VS Code extension, N-API bindings, and programmatic embedding run analysis in-process rather than by spawning the CLI, so they emit no telemetry today. Their `integration_surface` values are reserved for when they emit directly.

## Consent form in MCP clients

Agent users run Fallow through MCP and never see the one-time telemetry note of the human CLI. So the MCP server can ask the person once, in an MCP form (`elicitation/create`), whether to share usage data. The form tells what a yes turns on: telemetry for all Fallow runs on the machine, the coarse fields, the random install ID, and the endpoint.

- The form has one required checkbox, clear by default. Only a submit with the box checked runs `fallow telemetry enable`. A submit with the box clear, or a decline, runs `fallow telemetry disable`, which records the decision, so no surface asks again. A cancel, a missing field or a client error records nothing.
- The server sends the form after it answered the first tool call of the process, and only when no Fallow tool call has run for 20 seconds. The server cannot see other tools of the agent, so the form can still appear while the agent works with them. The server never mentions the form to the agent.
- Only clients that declare form elicitation on a protocol before `2026-07-28` get the form. The newer protocol does not allow requests from the server outside a tool call.
- The machine gets the form at most twice in total, at least 14 days apart, for all MCP servers on it together. The count and the time of the last form are in `telemetry-prompt.json` next to `telemetry.json`. They stay on the machine and are never uploaded.
- The form never appears in CI, when `DO_NOT_TRACK` or `FALLOW_TELEMETRY_DISABLED` holds an opt-out value, when `FALLOW_TELEMETRY` or `FALLOW_TELEMETRY_DEBUG` is set, after a recorded decision, or when the config folder cannot be written.

To keep the form off a fleet of machines, set `FALLOW_TELEMETRY_DISABLED=1` in the machine or container image.

## Agent Source

When telemetry is enabled and a run is classified as agent-driven, Fallow may emit one normalized `agent_source` value:

```text
none
codex
claude_code
cursor
copilot
opencode
aider
roo
windsurf
gemini
cline
continue
zed
goose
other_known
unknown
```

`none` appears in the list because it is the internal default before a run is classified, but it is never sent: `agent_source` is only emitted for runs Fallow identifies as agent-driven, and those are never `none`. Agents not on the list (for example enterprise IDE assistants) are grouped under `other_known`.

Fallow does not upload raw MCP client info, process names, parent process paths, editor identifiers, extension names, environment variable names, model names, account IDs, organization IDs, prompts, versions, or free-form vendor strings. Agent wrappers should use `FALLOW_AGENT_SOURCE=<allowlisted-value>` when the user has enabled telemetry; ambiguous sources emit `unknown`. **Setting `FALLOW_AGENT_SOURCE` never enables telemetry by itself and uploads no codebase content.**

When several agent environments coexist (for example one agent running inside another), heuristic `agent_source` attribution is best-effort and depends on environment iteration order. Set `FALLOW_AGENT_SOURCE` explicitly for deterministic attribution.

## What Is Never Collected

Fallow telemetry must not include:

- repository, organization, project, branch, or git remote names
- file paths, import specifiers, source snippets, or stack traces
- package, dependency, workspace, or framework package names
- raw command-line arguments
- exact result counts or per-rule result counts
- raw parent-run tokens, run IDs, or correlation IDs as event properties
- exact analyzed file or function counts, dependency counts, graph diameter, graph depth, or coupling metrics computed only for telemetry
- config contents or config values
- environment variable names or values
- raw errors, logs, or serialized exceptions
- machine, user, project, or repository identifiers

Hashing these values is not used as a workaround.

The one exception is the anonymous install grouping token (see "Agent Follow-up" and "Transport And Server Privacy" below). It is a freshly random value, never derived from your machine, user account, repository, project, file paths, environment, or any cloud response. It is created only after you explicitly opt in (or set `FALLOW_TELEMETRY=on`), deleted when you run `fallow telemetry disable`, and sent only as a private transport header for server-side grouping, never as an event property. It lets aggregate dashboards count distinct workflows per install instead of per run, which is why it is stable per install while still carrying none of the identifiers listed above.

## Agent Follow-up

The `--parent-run` flag is hidden from `--help`. `--parent-run` accepts only short ASCII tokens with letters, numbers, `_`, and `-`; paths and free-form values are dropped before upload. Inspect mode and JSON event properties never include the raw token. Instead, events expose `has_parent_run`, `run_role`, and `followup_kind` so aggregate dashboards can distinguish root runs from follow-up work. When telemetry is uploaded, a sanitized parent-run token may be sent as a private transport correlation header for server-side `distinct_id` grouping, not as an event property. JSON object outputs include `_meta.telemetry.analysis_run_id`, a short local ephemeral token that agents may pass back via `--parent-run` on a later command so Fallow can measure whether follow-up work improved aggregate findings. The token is not derived from repository, path, user, machine, project, or cloud response data.

Separately, when telemetry is enabled Fallow keeps one anonymous install grouping token in `telemetry.json`. It is minted the moment you opt in (`fallow telemetry enable`, or the first upload after `FALLOW_TELEMETRY=on`), reused unchanged on later runs, and deleted when you run `fallow telemetry disable`. It is a freshly random value, never derived from your machine, user, repository, project, file paths, environment, or cloud responses. Like the parent-run token, it is sent only as a private transport header (`X-Fallow-Install`) for server-side grouping, never as an event property, so the events Fallow serializes still carry no identifiers. It exists so aggregate dashboards can count distinct workflows per install per week rather than per run. `fallow telemetry status` reports only whether the token is present (never the token itself); `fallow telemetry inspect --example` lists the transport headers alongside the example payload.

Agents must not enable telemetry automatically. Telemetry turns on only by an explicit action of a person: `fallow telemetry enable` in a shell, the one-time MCP consent form (see "Consent form in MCP clients"), or an explicit CI environment configuration.

## Transport And Server Privacy

When telemetry is enabled and sending events:

- requests are HTTPS POST JSON to `https://api.fallow.cloud/v1/telemetry/events` (override the host with `FALLOW_API_URL`)
- no cookies are used
- telemetry requests do not carry an authentication token
- two private headers may accompany the request, both for server-side grouping and never written into the event body: `X-Fallow-Parent-Run` (a sanitized per-run correlation token, only when `--parent-run` was passed) and `X-Fallow-Install` (the anonymous random install grouping token described under "Agent Follow-up"). The install token is deleted on `fallow telemetry disable`
- your command does not wait for a telemetry upload. At exit Fallow appends the event to a local spool file (`telemetry-spool.jsonl`, next to `telemetry.json` in your config directory). This step uses local file I/O and makes no network request
- a later telemetry-enabled run uploads the spooled events on a background thread while Fallow runs. Delivery is best-effort and the spool is bounded. Events may be dropped if the machine stays offline or never runs Fallow again. Counts are a rough, biased sample of usage
- network errors are ignored and never affect command output or exit code
- telemetry is never written to stdout
- server-side handling must not enrich telemetry with customer, repository, organization, git, package-registry, or license data
- IP addresses are dropped or truncated as early as practical
- raw events are retained only for a short documented window, then deleted

Public reporting uses only coarse aggregate trends after privacy review.
