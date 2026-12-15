# Node bindings

Install `@fallow-cli/fallow-node`. Import `analyze`, `audit` and `similarCode`
as named ES exports or use `require`. Each function returns a promise.

```js
import { analyze, audit } from "@fallow-cli/fallow-node";

const unused = await analyze({ root: ".", kind: "dead-code", onlyRules: ["unused-file"] });
const changes = await audit({ root: ".", base: "HEAD^", onlyAnalyses: ["health"] });
```

Use `analyze()` for a combined check. To run one analysis, set `kind` to
`dead-code`, `architecture`, `duplication`, `health` or `flags`. Use `onlyAnalyses` or
`skipAnalyses` for analyses on combined runs and audits. Use `onlyRules` or `skipRules`
for rules on dead-code or architecture runs. Pass one list per call.

Read `exit_code` and `gate_outcomes` from the report. An invalid request
rejects the promise with a `FallowError`. Read `message`, `exitCode` and
`code`. Use `help` and `context` when available.

The `similarCode` function returns a precisely typed `SimilarCodeReport`.
Use `files` to limit the scope. The local companion must match the package
version. Ask the user before model setup. Review each candidate with the
[similar-code workflow](similar-code.md).
