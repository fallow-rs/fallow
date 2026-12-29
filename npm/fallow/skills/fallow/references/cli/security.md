# `security`: Security Candidate Detection

Fallow reports local security candidates for review. The `client-server-leak` rule checks whether client code reads a non-public environment variable directly or through an import.

Findings are not confirmed vulnerabilities. Use the structural trace to verify whether the value can actually reach client-bundled code. Public env conventions (`NODE_ENV`, `NEXT_PUBLIC_*`, `VITE_*`, `NUXT_PUBLIC_*`, `REACT_APP_*`, `PUBLIC_*`, `GATSBY_*`, `EXPO_PUBLIC_*`, `STORYBOOK_*`) are excluded.

The default report includes `weak-crypto`, `insecure-randomness`, `postmessage-wildcard-origin`, and findings with `source_backed: true`. A module import path alone does not qualify.

For `client-server-leak`, fallow keeps the whole trace if any name suggests a sensitive value, such as `DATABASE_URL`. A trace with only `PORT` and `HOST` counts as one omitted match. Use `--only-rules client-server-leak` to see all matches for this rule.

List codes or groups in `security.candidates` to include unverified matches. Use `--candidates` for all enabled rules. Neither setting enables a rule.

Read `matches_without_source_evidence` in JSON or `summary.matches_without_source_evidence` with `--summary`. This count shows how many matches fallow omitted for lack of source evidence. Use `--candidates` to include them. Older reports omit this field.

If the v4 defaults would remove all findings that fail a gate, the command exits 2 with a migration hint. Add `--candidates` to keep the v3 gate or list the affected rules in `security.candidates`.

The second rule family is a data-driven `tainted-sink` catalogue: syntactic dangerous-sink candidates across the catalogue categories listed below. Most rows require a non-literal argument; narrowly literal-aware rows flag deterministic unsafe literals such as wildcard `postMessage` origins, weak crypto algorithms, disabled TLS validation, and JWT algorithm findings. Fallow prefers false-negatives over false-positives.

| Category | CWE | Sink |
|----------|-----|------|
| `dangerous-html` | 79 | `innerHTML` / `outerHTML` / `insertAdjacentHTML` / `dangerouslySetInnerHTML` / iframe `srcdoc` (property, `setAttribute`, JSX `srcDoc`, Vue / Svelte / Angular bindings) / `Range.createContextualFragment` |
| `template-escape-bypass` | 79 | template-engine `SafeString(...)` wrapping a non-literal value |
| `command-injection` | 78 | `child_process` `exec` / `execSync` / `spawn` / `spawnSync` (provenance-gated to `node:child_process`) |
| `code-injection` | 94 | `eval` (also `(0, eval)`, `globalThis.eval`, a local alias) / `Function` constructor forms / string `setTimeout` / `vm.runInNewContext`, `vm.compileFunction` and `new vm.Script` (also a named or `require` binding) / `<script>` element `src` (property or `setAttribute`) and text |
| `dynamic-regex` | 1333 | `RegExp(...)` / `new RegExp(...)` with a non-literal pattern that traces to untrusted input |
| `redos-regex` | 1333 | vulnerable regex literals tested with source-backed input |
| `resource-amplification` | 400 | source-backed size into `Array(...)` / `new Array(...)` / `Buffer.alloc*` / `String.prototype.repeat` / `padStart` / `padEnd` (directly `Math.min`-clamped sizes stay quiet) |
| `dynamic-module-load` | 95 | dynamic `require(...)` |
| `sql-injection` | 89 | string concat or interpolated template into `.query()` / `.execute()`, and `sql.raw(...)`. Parameterized `` sql`${x}` `` and the object form `.execute({ sql, args })` are NOT flagged |
| `ssrf` | 918 | `fetch` / `got` / `ky` / `needle` / `request` / `axios` / `superagent` / `undici` / `http(s).request` |
| `path-traversal` | 22 | `path.join` / `path.resolve` with untrusted input in the argument, the same module or every direct importer / `node:fs` path methods / route `sendFile` |
| `header-injection` | 113 | response `setHeader` / `writeHead` with a value that traces to untrusted input |
| `open-redirect` | 601 | `res.redirect` / `location.href` / `location.assign` / `window.open` |
| `postmessage-wildcard-origin` | 346 | `postMessage(..., "*")` |
| `tls-validation-disabled` | 295 | HTTPS/TLS options with `rejectUnauthorized: false`, plus `NODE_TLS_REJECT_UNAUTHORIZED = "0"` |
| `cleartext-transport` | 319 | cleartext `http://` URLs in fetch-like calls and WebSocket constructors |
| `electron-unsafe-webpreferences` | 1188 | Electron `webPreferences` with unsafe literal options |
| `world-writable-permission` | 732 | `chmod` / `chmodSync` with world-writable modes |
| `insecure-temp-file` | 377 | predictable temporary file paths in `fs` writes |
| `mysql-multiple-statements` | 89 | MySQL connection options with `multipleStatements: true` |
| `permissive-cors` | 942 | CORS wildcard origin with credentials |
| `insecure-cookie` | 614 | cookie options missing or disabling `httpOnly` / `secure` |
| `mass-assignment` | 915 | source-backed `Object.assign(target, source)` |
| `weak-crypto` | 327 | runtime-selectable hash / cipher algorithm |
| `deprecated-cipher` | 327 | `crypto.createCipher` / `createDecipher` |
| `insecure-randomness` | 338 | `crypto.pseudoRandomBytes(...)` and token-like `Math.random()` use |
| `jwt-alg-none` | 347 | JWT signing with algorithm `none` |
| `jwt-verify-missing-algorithms` | 347 | `jsonwebtoken` verify calls missing an `algorithms` allowlist |
| `unsafe-buffer-alloc` | 1188 | `Buffer.allocUnsafe` / `allocUnsafeSlow` |
| `unsafe-deserialization` | 502 | `js-yaml` `load` / `node-serialize` |
| `angular-trusted-html` | 79 | Angular `bypassSecurityTrust*` |
| `nextjs-open-redirect` | 601 | Next.js `redirect` / `permanentRedirect` |
| `react-router-open-redirect` | 601 | React Router `redirect` / `redirectDocument` / `replace`, from `react-router` or `react-router-dom` |
| `remix-open-redirect` | 601 | Remix 3 `redirect` / `createRedirectResponse` |
| `dom-document-write` | 79 | `document.write` / `document.writeln` |
| `jquery-html` | 79 | jQuery `.html(value)` |
| `route-send-file` | 22 | Express / Fastify / Hono route `sendFile` |
| `webview-injection` | 94 | react-native-webview injected JavaScript |
| `prototype-pollution` | 1321 | `__proto__` writes and recursive merge sources |
| `zip-slip` | 22 | archive extraction destination paths |
| `nosql-injection` | 943 | Mongo / Mongoose query object passthrough |
| `ssti` | 1336 | template engine compile / render calls |
| `xxe` | 611 | XML parse calls |
| `secret-pii-log` | 532 | source-backed secrets or request PII reaching logs |
| `hardcoded-secret` | 798 | provider-prefix credentials and high-entropy literals assigned to secret-shaped identifiers (include-required) |
| `secret-to-network` | 201 | a non-public `process.env` / `import.meta.env` secret reaching a network call body (`fetch` / `axios` / `got` / ...) via same-identifier flow (include-required) |
| `llm-call-injection` | 1427 | an untrusted source reaching the prompt/messages argument of a known LLM-call sink (taint-path gated, pinned to distinctive LLM SDK call shapes) |
| `xpath-injection` | 643 | `xpath.select` / `select1` with a non-literal expression |

Build-config and test files are excluded from candidate generation. The open-redirect categories skip a target that starts with `/` and a literal character other than `/` or `\`, for example `` `/o/${id}` ``, because the target stays on the current origin. Set a code or group to `off`, `warn` or `error` in `rules`. A code takes precedence over a group in the same object. Explicit `off` stays off. Unset rules default to `warn` on `fallow security` except for `hardcoded-secret` and `secret-to-network`. Enable each opt-in code individually. Extend the built-in request object names with `security.requestReceivers`.

## Flags

<!-- generated:flags:security:start -->
| Flag | Type | Default | Description |
|---|---|---|---|
| `--only-rules` | `string` | - | Report only these rules or groups (comma-separated, repeatable). An empty list reports nothing. Use a report rule code or a group. Valid names: security-sinks, server-leaks, client-server-leak, server-only-import, angular-trusted-html, cleartext-transport, code-injection, command-injection, dangerous-html, deprecated-cipher, dom-document-write, dynamic-module-load, dynamic-regex, electron-unsafe-webpreferences, hardcoded-secret, header-injection, insecure-cookie, insecure-randomness, insecure-temp-file, jquery-html, jwt-alg-none, jwt-verify-missing-algorithms, llm-call-injection, mass-assignment, mysql-multiple-statements, nextjs-open-redirect, nosql-injection, open-redirect, path-traversal, permissive-cors, postmessage-wildcard-origin, prototype-pollution, react-router-open-redirect, redos-regex, remix-open-redirect, resource-amplification, route-send-file, secret-pii-log, secret-to-network, sql-injection, ssrf, ssti, template-escape-bypass, tls-validation-disabled, unsafe-buffer-alloc, unsafe-deserialization, weak-crypto, webview-injection, world-writable-permission, xpath-injection, xxe, zip-slip. Set rules.hardcoded-secret or rules.secret-to-network to warn or error to enable those opt-in rules. security.candidates controls evidence only. |
| `--skip-rules` | `string` | - | Exclude these rules or groups (comma-separated, repeatable). Use a report rule code or a group. Valid names: security-sinks, server-leaks, client-server-leak, server-only-import, angular-trusted-html, cleartext-transport, code-injection, command-injection, dangerous-html, deprecated-cipher, dom-document-write, dynamic-module-load, dynamic-regex, electron-unsafe-webpreferences, hardcoded-secret, header-injection, insecure-cookie, insecure-randomness, insecure-temp-file, jquery-html, jwt-alg-none, jwt-verify-missing-algorithms, llm-call-injection, mass-assignment, mysql-multiple-statements, nextjs-open-redirect, nosql-injection, open-redirect, path-traversal, permissive-cors, postmessage-wildcard-origin, prototype-pollution, react-router-open-redirect, redos-regex, remix-open-redirect, resource-amplification, route-send-file, secret-pii-log, secret-to-network, sql-injection, ssrf, ssti, template-escape-bypass, tls-validation-disabled, unsafe-buffer-alloc, unsafe-deserialization, weak-crypto, webview-injection, world-writable-permission, xpath-injection, xxe, zip-slip. Set rules.hardcoded-secret or rules.secret-to-network to warn or error to enable those opt-in rules. security.candidates controls evidence only. |
| `--runtime-coverage` | `string` | - | Path to runtime coverage input (a V8 directory, a single V8 JSON file, or an Istanbul `coverage-final.json`). Adds runtime execution state to `tainted-sink` candidates as a ranking signal. A single local capture is free; continuous or multi-capture monitoring requires a license (see `fallow license`) |
| `--min-invocations-hot` | `string` | `100` | Minimum invocation count to classify a function as a hot path when `--runtime-coverage` is set |
| `--file` | `string` | - | Only report security candidates in or reachable from the specified files (repeatable). Fallow still builds the full project graph and scopes output to matching anchors or trace hops |
| `--gate` | `new\|newly-reachable` | - | Opt-in regression gate: exit with code 8 when the change adds a security-sink candidate (`new`) or makes one reachable from an entry point (`newly-reachable`). `new` needs a diff source (`--changed-since`, `--diff-file`, or `--diff-stdin`) and checks changed lines only. `newly-reachable` compares with the merge base of `HEAD` and `--changed-since <ref>`; a diff-only input exits with code 2. On a failed verdict, human output says `REVIEW REQUIRED`. JSON output adds a `gate` block (`mode`, `verdict`, `new_count`), and SARIF output holds the verdict in `run.properties.fallowGate`. |
| `--candidates` | `bool` | `false` | Include unverified matches from all enabled categories for review |
| `--surface` | `bool` | `false` | Include the attack-surface inventory in JSON output |

Common global flags for this command: [`--format`](global-flags.md), [`--quiet`](global-flags.md), [`--changed-since`](global-flags.md), [`--diff-file`](global-flags.md), [`--diff-stdin`](global-flags.md), [`--workspace`](global-flags.md), [`--changed-workspaces`](global-flags.md).
<!-- generated:flags:security:end -->
## Examples

```bash
fallow security --format json --quiet
fallow security --ci --sarif-file fallow-security.sarif
git diff --unified=0 origin/main...HEAD | fallow security --diff-file -
# Regression gate: fail (exit 8) only on candidates introduced in the changed lines
fallow security --gate new --changed-since origin/main --candidates
git diff --cached --unified=0 | fallow security --gate new --diff-stdin --candidates

# Reachability gate: fail when existing sinks become entry-point reachable
fallow security --gate newly-reachable --changed-since origin/main --candidates
```

## JSON Output Structure

```json
{
  "kind": "security",
  "protocol_version": 1,
  "schema_version": 1,
  "type_aware": { "enabled": false, "version": null },
  "version": "4.1.0",
  "elapsed_ms": 42,
  "config": {
    "rules": {
      "security_client_server_leak": {
        "configured": "off",
        "effective": "warn"
      },
      "security_sink": {
        "configured": "off",
        "effective": "warn"
      }
    },
    "categories_include": null,
    "categories_exclude": null
  },
  "findings": [],
  "summary": { "by_rule": {} },
  "matches_without_source_evidence": 0,
  "unresolved_edge_files": 0,
  "unresolved_callee_sites": 0,
  "unresolved_callee_diagnostics": null
}
```

`fallow security --summary --format json --quiet` emits the same `kind`, `schema_version`, `version`, `elapsed_ms`, and `config` metadata, but replaces candidate arrays with `summary` aggregate counts:

```json
{
  "kind": "security",
  "protocol_version": 1,
  "schema_version": 1,
  "type_aware": { "enabled": false, "version": null },
  "version": "4.1.0",
  "elapsed_ms": 42,
  "config": {
    "rules": {
      "security_client_server_leak": {
        "configured": "off",
        "effective": "warn"
      },
      "security_sink": {
        "configured": "off",
        "effective": "warn"
      }
    },
    "categories_include": null,
    "categories_exclude": null
  },
  "summary": {
    "security_findings": 0,
    "by_severity": {
      "high": 0,
      "medium": 0,
      "low": 0
    },
    "by_category": {},
    "by_reachability": {
      "entry_reachable": 0,
      "untrusted_source_reachable": 0,
      "arg_level": 0,
      "module_level": 0,
      "crosses_boundary": 0,
      "source_backed": 0
    },
    "by_runtime_state": {
      "runtime_hot": 0,
      "runtime_cold": 0,
      "never_executed": 0,
      "low_traffic": 0,
      "coverage_unavailable": 0,
      "runtime_unknown": 0,
      "not_collected": 0
    },
    "matches_without_source_evidence": 0,
    "unresolved_edge_files": 0,
    "unresolved_callee_sites": 0,
    "attack_surface_entries": 0
  }
}
```

Each finding includes `kind`, `path`, `line`, `col`, `evidence`, `trace`, `actions`, `severity`, and optional `reachability`. `severity` is a review-priority tier (`high`, `medium`, or `low`) derived from reachability, boundary, source-backed, and runtime-hot signals; it is not a verified vulnerability verdict and does not change gate or exit semantics. SARIF maps high and medium candidates to `warning`, and low candidates to `note`. `tainted-sink` findings additionally carry `category` (the catalogue id, e.g. `"dangerous-html"`) and `cwe`. `client-server-leak` findings carry `category` (`"client-server-leak"` for a secret leak, `"server-only-import"` for server-only code) and omit `cwe`. `tainted-sink` findings can also include `reachability.untrusted_source_trace` when a module with a known untrusted source imports the sink module (a test, story or tooling-config file, and a `process.env` secret, never start this trace); it is ranking and triage context only, not proof that a specific value reaches the sink. When set, `reachability.taint_confidence` tiers the association as `"arg-level"` (the sink argument traces to a same-module source read, strong) or `"module-level"` (only the module is import-reachable from a source, weak); tier from this field rather than the evidence text. For arg-level findings the trace's first hop points at the actual source-read line, and module-level source hops carry the role `"module-source"`. `unresolved_edge_files` (client-server-leak) and `unresolved_callee_sites` (tainted-sink) are in-band blind-spot counters: a zero finding count with a non-zero counter is not a clean bill. When no analyzed file has a top-level `"use client"` directive, `workspace_diagnostics[]` carries `client-server-leak-no-client-roots` and the human output prints a blind-spot line: the rule had no starting point, so its zero count measures nothing. Suppress a verified false positive with `// fallow-ignore-file server-leaks` (client-server-leak, in the client file or in the shared module that `stable_group_id` names) or `// fallow-ignore-file security-sinks` (any tainted-sink category).

When present, `unresolved_callee_diagnostics` adds bounded unresolved-callee metadata for follow-up review: `sampled[]` rows with `path`, `line`, `col`, `reason`, and `expression_kind`, `top_files[]` counts, `by_reason[]` counts, and the emitted sample/top-file limits. It is blind-spot metadata, not a finding list, and follows the same `--file`, `--workspace`, `--changed-since`, and `--gate new` scoping as security candidates.

Every finding also carries an agent-actionable `candidate { source_kind, sink, boundary }`, an optional `taint_flow { source, sink, path }`, a `finding_id` and an optional `stable_finding_id`:

- `candidate.source_kind`: the untrusted-input kind that reaches the sink, as a stable catalogue id (`"http-request-input"`, `"process-env"`, `"process-argv"`, `"message-event-data"`, `"location-input"`, ...). Absent when no source matched (always absent for `client-server-leak`). Treat an unknown id as an untrusted source of unknown kind; never drop the candidate on that basis.
- `candidate.sink`: a self-contained sink (`path`, `line`, `col`, `category`, `cwe`, `callee`, optional `imported_callee` and `url_shape`), actionable without reading the rest of the finding. For a call sink, `callee` is the name at the call site, and `imported_callee` is the exported name when the code calls an import under an alias: `import { redirect as go }` gives `callee: "go"` and `imported_callee: "redirect"`. URL-category sinks use `url_shape` to distinguish `fixed-origin-dynamic-path` from `dynamic-origin` when the construction is statically visible.
- `candidate.boundary`: `client_server` (a `"use client"` file in the trace), `cross_module` (the source reaches the sink across import hops), and optional `architecture_zone` (`from`/`to`) when the anchor also crosses a declared architecture boundary.
- `candidate.network`: present only on `secret-to-network` (#890) candidates. `destination` is the network call's URL when it is a static literal (usually intended auth) or absent when the destination is dynamic (the higher-signal exfil case). Use it to triage exfil from intended auth without re-reading source.
- There is no `impact` field: deciding exploitability is the verifying agent's job; `severity` is only the review-priority tier.
- `taint_flow`: present only when an untrusted source is import-reachable to the sink. `path` is the compact `{ intra_module, cross_module_hops }` shape; the full ordered hops stay in `reachability.untrusted_source_trace`.
- `finding_id`: a location id, identical across runs for the same rule/path/line/column and identical to SARIF `partialFingerprints["fallowSecurity/v2"]`. Use it to join JSON with SARIF. An edit above the sink changes it. On upgrading from line-only IDs, regenerate candidates and their verdicts together, including ID-based evaluation labels. Saved candidate/verdict pairs from the same version remain usable; old review history does not transfer automatically to the new IDs.
- `stable_finding_id`: a line-independent id of the form `sec1:<16 hex digits>`. It hashes the rule, the project-relative path and the exact text of the full sink expression (the full assignment, or the full call with all arguments), so whitespace, comments, line breaks, trailing commas and an edit above the sink do not change it. A new quote style changes the text of a string literal and gives a new id. A hard-coded secret hashes its binding name and provider family, never the value. A client-server leak hashes the paths of its first and last trace hop and the names of the env secrets that it reads. Identical sinks in one file get the suffix `~1`, `~2` and so on; an inline suppression does not move these suffixes. Key stored verdicts by this id. `fallow security survivors` accepts it or `finding_id` in a verdict. The field is absent for a sink in Vue, Svelte or Angular template markup and when fallow cannot read the anchor file; use `finding_id` then.

- `stable_group_id`: present only on a transitive `client-server-leak` or `server-only-import` candidate, of the form `secg1:<16 hex digits>`. It names the shared module that brings the leak into the client cone: the `secret-source` hop of a secret leak, or the last `intermediate` hop of a server-only import. Candidates of several client files that reach the sink through one module have the same value, and a client file that starts to import the module later joins the group. It hashes the rule, the paths of that hop and the last hop, and the env secret names. A candidate whose client file reads the secret or imports the server-only module itself has no group id. A `// fallow-ignore-file server-leaks` comment in the shared module removes every candidate of the group, and a secret that the client file reaches only through the suppressed import; the candidate offers it as a second `suppress-file` action.

## Verify candidates: `security survivors`

`fallow security` reports candidates, not verified vulnerabilities. A verifier (a person or an agent) reads each candidate and writes one verdict for it. `fallow security survivors` then joins the candidates with the verdicts and reports the candidates that the verifier kept. Fallow does not write verdicts.

1. Save the candidates:

   ```bash
   fallow security --candidates --format json --surface --quiet > fallow-security.json
   ```

2. Write a verdict file. Each verdict needs `schema_version` with the exact value `"fallow-security-verdict/v1"`, `finding_id` and `verdict`. A missing or different `schema_version` makes the command exit 2.

   ```json
   [
     {
       "schema_version": "fallow-security-verdict/v1",
       "finding_id": "sec1:0123456789abcdef",
       "verdict": "survivor",
       "reason": "The request query value reaches execSync without validation.",
       "impact": "Command injection through the id query parameter.",
       "fix_direction": "avoid-shell"
     }
   ]
   ```

   - `finding_id` accepts the candidate `finding_id` or its `stable_finding_id`. Use `stable_finding_id` when the file must stay valid after an edit or a rebase.
   - `finding_id` also accepts a `stable_group_id`. The verdict then applies to each candidate of the group that has no verdict of its own, also to a candidate of a client file that joins the group later. A verdict for one candidate wins over the verdict for its group.
   - `verdict` is `survivor`, `dismissed` or `needs-human-review`.
   - The optional fields `reason`, `rationale`, `confidence`, `impact` and `fix_direction` go into the survivor output. The command accepts other fields, such as `evidence_checked` and `dismissal_reason`, but does not show them.
   - The file can also be a wrapper object: `{ "schema_version": "fallow-security-verdicts/v1", "verdicts": [ ... ] }`.
   - The command rejects an unknown `verdict` value, two verdicts for one candidate (also when each uses a different id), two verdicts for one group, an unsupported `schema_version`, and a verdict that matches no candidate.

3. Render the survivors:

   ```bash
   fallow security survivors --candidates fallow-security.json \
     --verdicts verdicts.json --require-verdict-for-each-candidate --format json
   ```

| Flag | Description |
|---|---|
| `--candidates <PATH>` | The saved `fallow security --format json` output (required) |
| `--verdicts <PATH>` | The verdict file (required) |
| `--require-verdict-for-each-candidate` | Exit 2 when a candidate has no verdict. Use it in CI |
| `--format human\|json` | Output format, default `human` |
| `-o, --output-file <PATH>` | Write the report to a file |

The JSON output has `kind: "security-survivors"`. `survivors` and `needs_human_review` are objects keyed by the candidate `finding_id`. `summary.unverdicted` counts the candidates without a verdict:

```json
{
  "kind": "security-survivors",
  "protocol_version": 1,
  "schema_version": 1,
  "type_aware": { "enabled": false, "version": null },
  "version": "4.1.0",
  "elapsed_ms": 3,
  "summary": {
    "candidates": 4,
    "verdicts": 4,
    "survivors": 1,
    "dismissed": 2,
    "needs_human_review": 1,
    "unverdicted": 0
  },
  "survivors": { "5add87d1f71ac657": { "...": "..." } },
  "needs_human_review": { "9c04e2b7a1d3f580": { "...": "..." } }
}
```

The [Security agent verification](https://fallow.tools/docs/cli/security-agent-verification/) page gives the verifier packet, the prompt contract and the full verdict schema.
