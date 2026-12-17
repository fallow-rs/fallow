# Node bindings

Install `@fallow-cli/fallow-node`. Import `analyze`, `audit`, `guard`,
`inspect` and `similarCode` as named ES exports or use `require`. Each
function returns a promise.

```js
import { analyze, audit, guard, inspect } from "@fallow-cli/fallow-node";

const unused = await analyze({ root: ".", kind: "dead-code", onlyRules: ["unused-file"] });
const changes = await audit({ root: ".", base: "HEAD^", onlyAnalyses: ["health"] });
const rules = await guard({ files: ["src/new.ts"] });
const evidence = await inspect({ target: { type: "file", file: "src/index.ts" } });
```

Use `analyze()` for a combined check. To run one analysis, set `kind` to
`dead-code`, `architecture`, `duplication`, `health` or `flags`. Use `onlyAnalyses` or
`skipAnalyses` for analyses on combined runs and audits. Use `onlyRules` or `skipRules`
for rules on dead-code or architecture runs. Pass one list per call.

Set `summary: true` on `analyze` or `audit` for counts without individual
findings. For example, `analyze({ kind: "flags", summary: true })` returns
`total_flags` and omits `feature_flags`. Gates still use all findings.

Use `audit({ view: "brief" })` for a review brief. Use `guard` before
creating a file to check which boundaries and policy rules apply.
To inspect an export, set `target` to
`{ type: "symbol", file: "src/index.ts", exportName: "main" }`.

Read `exit_code` and, for gated analyses, `gate_outcomes` from the report. An invalid request
rejects the promise with a `FallowError`. Read `message`, `exitCode` and
`code`. Use `help` and `context` when available.

The `similarCode` function returns a precisely typed `SimilarCodeReport`.
Use `files` to limit the scope. The local companion must match the package
version. Ask the user before model setup. Review each candidate with the
[similar-code workflow](similar-code.md).
