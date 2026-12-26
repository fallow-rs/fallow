# @fallow-cli/fallow-node

Native Node.js bindings for fallow's main analyses.

## Install

```bash
npm install @fallow-cli/fallow-node   # or: pnpm/yarn/bun add @fallow-cli/fallow-node
```

## Usage

ES modules:

```js
import { analyze } from "@fallow-cli/fallow-node";

const report = await analyze({ kind: "dead-code", root: "." });
```

CommonJS:

```js
const { analyze } = require("@fallow-cli/fallow-node");

analyze({ kind: "dead-code", root: "." }).then((report) => {
  console.log(report);
});
```

The ES module entry also has a default export with all functions.

## API

- `analyze(options?)` runs the combined analysis by default. To run one check, set `kind` to `dead-code`, `architecture`, `duplication`, `health`, or `flags`.
- `audit(options?)` compares changes with a Git base.
  The default is `kind: "report"`. Set `kind: "brief"` for a review brief.
- `guard({ files: ["src/new.ts"] })` lists the architecture rules for a path, even if the file does not exist.
- `impactClosure({ file: "src/index.ts" })` lists the files that depend on the specified file, directly or indirectly.
- `inspect({ target: { type: "file", file: "src/index.ts" } })` collects evidence for one file. Use `type: "symbol"` with `exportName` for one export.
- `project(options?)` lists files, entry points, plugins, and workspaces. To select sections, pass `sections` with one or more of `"files"`, `"entry_points"`, `"plugins"`, and `"boundaries"`.
- `security(options?)` returns findings and gate outcomes. Use `files` to limit the report to specific files. Set `summary: true` to get counts and gate outcomes without individual findings.
- `similarCode(options?)` finds candidates for review.

For any `analyze` or `audit` kind, set `summary: true` to
get counts without individual findings. Read `summary.total_findings`
or `total_flags` for flags. Gates use the full report. Omit `summary`
to read the findings.

For combined runs and audits, use `onlyAnalyses` or `skipAnalyses` with
`dead-code`, `architecture`, `duplication`, or `health`. Pass one list per call.
A combined run treats dead code and architecture as separate reports.
An audit includes architecture in the dead-code check. To check only
architecture, use `audit({ onlyAnalyses: ["architecture"] })`.

All functions are async and return the same JSON-shaped report contracts that the CLI emits for `--format json`.

`similarCode` is opt-in and advisory. It resolves and verifies the
exact-version `fallow-similar-code` companion before project source is read,
then returns unverified semantic candidates from the pinned local model. It
never downloads the model. Run `fallow similar-code setup --local` separately
after explicit user confirmation.

Enum-like option values use lowercase CLI-style strings such as `"exact"`, `"cyclomatic"`, `"handle"`, and `"low"`.

Pass `onlyRules: ["unused-file", "unused-deps"]` with `kind: "dead-code"` to select
checks. Use `skipRules: ["unused-file"]` to omit a check from the default report.
With `kind: "health"`, use `onlyRules: ["complexity", "untested-file"]` to
select the four complexity rules and file coverage gaps. To omit both
coverage rules from a report, use `skipRules: ["coverage-gaps"]`.
With `kind: "duplication"`, use `onlyRules: ["code-duplication"]` for clones or
`onlyRules: ["suppressions"]` for both marker rules. To omit one marker rule,
use `skipRules: ["stale-suppression"]` or `skipRules: ["invalid-suppression-marker"]`.
Use one list per call. An empty `onlyRules` list selects no findings.
An empty `skipRules` list excludes none.

The shared options for `security`, `project`, and `impactClosure` are `root`, `configPath`, `allowRemoteExtends`, `noCache`, and `threads`.

- `security` also accepts `diffFile`, `changedSince`, `workspace`, `changedWorkspaces`, and `explain`. Set production mode in the project config.
- `project` also accepts `production`. The default report has `kind: "project-info"`. If `sections` includes `"boundaries"`, the report has `kind: "list-boundaries"` and includes any other selected sections.
- `impactClosure` also accepts `production`. It follows dependencies across all workspaces in the project.

Pass a plain object or a class instance as options. Fallow reads each own or inherited getter and non-function property one time. It ignores methods and setter-only properties. An instance with no readable options rejects with `FALLOW_INVALID_INPUT`.

See the declarations for the options of each analysis. Where supported, `diffFile` accepts a path to a unified diff file. Only the CLI reads diffs from stdin. A relative `diffFile` resolves against `root`. A relative `configPath` resolves against the current working directory. Pass an absolute `configPath` when your process runs outside `root`.

The public declarations live in `types/index.d.ts`. The package-level
`index.d.ts` is a generated entry point that re-exports that canonical source.
This keeps the package root stable when NAPI-RS regenerates its temporary
declarations during a native build. When you use this package directly from a
source checkout, run `npm run publish:prepare` in `crates/napi` first. That
script copies the shared `types/output-contract.d.ts` declarations into
`crates/napi/types/`. The `npm pack` command runs this step automatically
through its `prepack` hook unless npm has `ignore-scripts` enabled.

A failed gate resolves with the report. Check `exit_code` and `gate_outcomes`. An invalid request or an analysis error rejects the promise with a `FallowError`. The error has these fields.

- `message`
- `exitCode`
- `code`
- optional `help`
- optional `context`
