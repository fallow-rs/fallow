# Type-aware TypeScript analysis

Fallow's default analysis is syntactic and independent of Node.js
or TypeScript. `--type-aware` opts into a bounded TypeScript-Go semantic pass
after Fallow's normal project analysis. The capability is a stable, optional
Fallow contract. Its exact-version TypeScript-Go adapter uses an upstream
unstable API, but that instability is contained behind Fallow's versioned wire
protocol and fail-closed evidence boundary.

Type-aware analysis provides five project-wide capabilities:

- exact symbol-use, TypeScript contract, and validated framework-contract decisions for existing dead-code candidates
- symbol traces with namespaces, aliases, and re-export hops
- package API surfaces and cross-file private type leaks
- exact-symbol impact paths and targeted-test suggestions
- advisory public-signature type coupling

Repository development uses the checked-in companion:

```bash
npm ci --prefix tools/type-aware-sidecar
FALLOW_TYPE_AWARE_BIN="$PWD/tools/type-aware-sidecar/fallow-type-aware.mjs" \
  target/release/fallow dead-code --only-rules unused-class-member --type-aware \
  --format json --quiet
```

The `fallow` package does not install the companion, because the companion
brings TypeScript 7 (about 30 MB). A project that uses `--type-aware` installs
it at the same version as `fallow`:

```bash
npm install --save-dev fallow fallow-type-aware@<fallow version>
npx fallow dead-code --only-rules unused-class-member --type-aware --format json --quiet
```

The `fallow` launcher looks for the companion next to the `fallow` package
first (npm and Yarn hoist it there). This step uses the module resolution of
Node.js, which includes the directories in `NODE_PATH`. The launcher then looks
from the project root (pnpm links the companion only there). It accepts a
companion from the second step only when it is in the same `node_modules` tree
as the running `fallow` package. It accepts only an exact version match and
passes the executable path to the native binary.

`pnpm exec` in a project can run code of that project before `fallow` starts.
It puts `node_modules/.bin` of the project first in `PATH`, so a package of the
project can supply the `node` command. With the global virtual store, pnpm 11
and 12 also put the `node_modules` of the project in `NODE_PATH`, so a global
`fallow` can find the companion of the project. Use `pnpm exec` only in a
project that you trust.

Bun with `linker = "isolated"` and `globalStore = true` puts `fallow` and the
companion in separate directories of one shared store. The launcher then takes
the companion from the `node_modules` tree of the path that started `fallow`,
not from the working directory. It accepts the companion only when it is in the
same store as the running `fallow`. Bun resolves links before the launcher
starts for `bun node_modules/fallow/bin/fallow`, so that form does not find the
companion. Use `bun run fallow` or `bunx fallow`.

pnpm with `enableGlobalVirtualStore: true` also puts each package in its own
directory of a shared store. The launcher uses the same rule as for Bun, so a
direct call of `node_modules/.bin/fallow` finds the companion with pnpm 10, 11,
and 12. With pnpm 12, the shim passes the project path through `NODE_PATH` when
`extendNodePath` is enabled (the default). When `extendNodePath` is disabled,
use `pnpm exec fallow`. On Windows monorepos where `fallow` is installed only
in a workspace package, the pnpm 12 shim writes the workspace root
`.pnpm/node_modules` path into `NODE_PATH` without `.bin/..`, so use
`pnpm exec fallow` or add `fallow` to the workspace root.

The type checker reads the package files of a pnpm or Bun global store only
when a dependency link in a `node_modules` directory of the project leads into
that store. Fallow applies the same rule to the declaration paths in the
result. It refuses each other file outside the project, also the index files of
the store. A warning then names the packages whose types are missing.

A global `fallow` needs the companion in the same global install
(`npm install --global fallow-type-aware@<fallow version>`). When npx or
another package runner installs `fallow` in its own cache, start both packages
together (`npx -p fallow@<version> -p fallow-type-aware@<version> fallow`), or set
`FALLOW_TYPE_AWARE_BIN` to the companion executable. The GitHub Action and the
GitLab template install the companion themselves, unless type-aware analysis is
turned off. With `FALLOW_SKIP_INSTALL=true`, the GitLab job must install the
companion together with `fallow`. Without the companion, `--type-aware`
and `type-aware status` name the install command.

A `fallow` binary from Homebrew, `cargo install`, or a release archive has no
npm launcher, so it does not find a global companion. On macOS and Linux, run
`fallow setup type-aware setup` once:

```bash
fallow setup type-aware setup
```

The command does these steps:

1. It runs `node` from `PATH` and reads `process.platform`, `process.arch` and
   the Node version. The TypeScript platform package follows Node, not Fallow:
   an x64 Node on an arm64 Mac gets the x64 bundle. Node 20 or later is
   necessary.
2. It shows the bundle, the source URL, the target directory and the license
   notice, and asks for approval. A caller with no terminal must pass `--yes`.
3. It downloads `fallow-type-aware-<platform>-<arch>.tar.gz`, its `.sig`
   file and its `.mldsa65.sig` file from the GitHub release of its own
   version. The download honors `HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY`,
   `NO_PROXY` and `FALLOW_CA_BUNDLE`. `--from <file>` installs a bundle that
   you copied to the machine. The signatures must be next to it as
   `<file>.sig` and `<file>.mldsa65.sig`.
4. It checks the detached Ed25519 and ML-DSA-65 signatures with the release
   keys that the binary holds, before it reads the archive. A bundle without an
   ML-DSA-65 signature is refused. Then it checks that the bundle
   manifest names this Fallow version, the Node platform and the wire protocol
   of this Fallow build.
5. It holds a lock file (`.setup.lock`) in the setup directory, so a second
   setup stops, and unpacks the bundle into a temporary directory. A previous
   install of the same version moves aside, the new one moves into place, and
   only then is the previous one deleted. When the move fails, the previous
   install moves back, and the error names its directory when that also
   fails. A crash between the two moves leaves the previous install in
   `.previous-<version>-<pid>`: run the setup again. The directory has the
   Fallow version in its name:

   | Platform | Directory |
   | --- | --- |
   | macOS | `~/Library/Application Support/fallow/fallow-type-aware/<version>/` |
   | Linux | `$XDG_DATA_HOME/fallow/fallow-type-aware/<version>/`, else `~/.local/share/fallow/fallow-type-aware/<version>/` |

The bundle holds the companion, the `typescript` package that
`tools/type-aware-sidecar/package-lock.json` pins, and the TypeScript platform
package of that Node platform. `THIRD_PARTY_NOTICES.md` at the root of the
bundle names the Apache-2.0 license and notice files of the TypeScript
packages. Fallow never talks to the npm registry in this route.

The companion still runs on Node. An editor can start `fallow-lsp` with a
shorter `PATH` than your shell. When the companion finds no `node`, it reports
that Node.js 20 or later must be on `PATH`. At each start, the launcher also
compares `process.platform` and `process.arch` of that `node` with
`bundle.json`. A different Node (for example an x64 Node after setup with an
arm64 Node) stops with a message that names the node on `PATH` and
`fallow setup type-aware setup`. A missing or damaged `bundle.json` stops with a
message too.

After a Fallow upgrade, the installed companion stays in use while it speaks
the same wire protocol (`wire_protocol_version` in
`crates/engine/type-aware-protocol.json`). Discovery prefers the install of the
running Fallow version. Otherwise it takes the newest install with the same
protocol, by semantic version precedence (a release before its prereleases),
so the order of the directories does not change the choice. When the
protocol changes, `type-aware status` names `fallow setup type-aware setup` again.
A companion of an older protocol refuses the request with
`unsupported protocol_version` before it answers, and Fallow then adds the
same hint: run `fallow setup type-aware setup`, or install the companion of this
version from npm. Wire protocol 17 adds the `edit_blockers` field on
`symbol-use` data so leading comments withhold auto-fixes without downgrading
semantic completeness. Wire protocol 18 adds the `scope_files` request field so
production runs scope scan-time uncertainty recorders to reachable production
files and demote out-of-scope hits to `edit_blockers`. Wire protocol 19 adds
`projects` on every `symbol-use` query result and drops raw decision counters
from wire `projects[]` entries so Fallow computes all global and per-project
counts from final reconciled decisions. Wire protocol 23 adds the
`unresolved-types` edit blocker. Wire protocol 24 adds the
`build-output-types` edit blocker. Wire protocol 25 adds the optional
`input_gaps` field on query results. Wire protocol 26 adds the gap reason
`unresolved-types`. Wire protocol 27 changes no field. The companion refuses a
request path that a link leads outside the root, and it reads each request line
with a byte limit. `fallow setup type-aware cleanup` removes every install except
the one that Fallow uses now, and the `.partial-` and `.previous-`
directories that an interrupted setup leaves. It keeps those directories
while a setup holds the lock. It also asks for approval, or needs `--yes`.

Windows has no setup bundle. There, the npm launcher starts the companion
through Node, so install `fallow` and the companion from npm. On every
platform you can also set `FALLOW_TYPE_AWARE_BIN` to a trusted companion
executable, in the environment that starts Fallow.

`--type-aware`, `type-aware status`, and `mutation --typecheck` name these
steps instead of the npm project commands when two conditions are true:

- The executable name is `fallow`, `fallow-lsp`, `fallow-mcp`, or
  `fallow-multicall`.
- The real path of the executable has no `node_modules` directory.

The companion depends on `typescript@7.0.2`, accepts any TypeScript 7 release that a package manager override selects, and uses `typescript/unstable/sync`, which
runs the native TypeScript-Go backend. The canonical protocol manifest at
`crates/engine/type-aware-protocol.json` owns the wire version, semantic schema,
operations, backend identity, and session envelope. Generated Rust and
JavaScript constants keep the native client, sidecar, corpus, and editor bundle
on that single contract. Fallow accepts a companion of another release when
it speaks the same `wire_protocol_version`, so every change of the wire format
must raise that version. `crates/type-aware/type-aware-protocol-contract.json` pins a
SHA-256 of the contract sources to the version: the manifest, the request and
response modules of the sidecar (`protocol.mjs`, `cli.mjs`,
`response-normalization.mjs`), and the serde wire types of the Rust client,
with the shared `fallow-types` and `fallow-output` types that they use,
transitively. A field type that no listed source defines stops the hash, so
a new wire type cannot drop out of it. Comments, whitespace, an external
test module file and the inline `mod tests` do not count. The response values
that other sidecar modules build, for example `call-evidence.mjs`, count only
through the Rust types that parse them: a response that a new Fallow cannot
parse changes those types and therefore the hash.
`node --test scripts/type-aware-protocol-contract.test.mjs` fails when the
contract changes without a new version, and when the pin differs from the
pin on `origin/main` without a version above it (the base check skips when
that ref does not exist). Raise the version, run `npm run generate:contracts`,
then run `node scripts/type-aware-protocol-contract.mjs --write`. The writer
refuses a changed contract at the pinned version and a version below it. The
pin also records `hash_method`; a change of the hash computation raises it,
and only then may the writer record a new hash at the same version. Fallow only changes a finding when the checker
resolves an exact declaration identity, or when a class member matches an in-program structural call with witnessed class-to-receiver flow (`role: "structural-call"`). Name-only matches are never enough.

A class-member identity holds the path, the position, the member name and the
owner. The syntactic pass names the owner after the export, so a member of the
default-exported class has the owner `default`. The companion accepts that
owner only for a top-level class with `export default class`, or for a class
that `export default Name;` or `export { Name as default };` exports from the
same file. The response keeps the owner of the request, and the native client
still rejects a response with a different path, position, name or owner.

### Experimental tsrs backend

`FALLOW_TYPE_AWARE_BACKEND=tsrs` selects [tsrs](https://github.com/oxc-project/tsrs),
a Rust port of the TypeScript 7 checker. It serves the same `sync` API
(`unstable/sync` on older builds). The manifest `backend` object is the default backend, and
`experimental_backends` lists the opt-in backends. Each backend has its npm
package, the `version` that the repository tests, and a `supported_ranges`
list. Each range goes from `minimum_version` (inclusive) to `below_version`
(exclusive). The ranges are ascending and disjoint, and a version is supported
when it is in one of them. Only `major.minor.patch` counts, so a tsrs build
tag or a TypeScript prerelease stays in range. The native client and the
sidecar both read the selection. The sidecar reports the version that it
resolved, and the client rejects a status or analysis response from another
backend family or from a version outside the supported ranges.

An experimental backend refines findings, but its evidence never makes a fix
eligible: guarded fixes need the corpus evidence of the default backend. The
audit base-snapshot cache key includes the selection. The corpus runner
forwards the selection, and it accepts a non-default backend only for
`prepare`, `focused`, `discover`, `measure`, `evidence` and `verify-ledger`
with a non-canonical `--out-dir`. The tracked evidence stays on the default
backend.

`tsrs` is an optional peer dependency of `fallow-type-aware`. A project can
reuse the tsrs that it already installs when the version is in the supported
ranges (`>=0.18.0 <1.0.0 || >=7.1.0 <8.0.0`). tsrs `0.25.0-ts7.1.0-beta` was
the last release with `0.x` numbers. From `7.1.0-beta.tsrs2` to
`7.1.0-beta.tsrs9`, tsrs used the TypeScript version that it ports, with a
`tsrsN` tag. From `7.1.0-rc.1`, tsrs takes the TypeScript major and minor and
keeps its own patch number, for example `7.1.0-rc.1`, `7.1.0`, `7.1.1` and
`7.2.0-beta.1`. All these schemes port TypeScript 7, so the backend accepts
them. Build metadata such as `+ts7.1.2` does not count. The second range does
not accept a TypeScript 8 port. The peer range is `*` because npm excludes the
prerelease versions that tsrs publishes from every bounded range. To install
the tested version where the companion can resolve it:

```bash
npm install --save-dev tsrs@7.1.0-rc.1
FALLOW_TYPE_AWARE_BACKEND=tsrs npx fallow setup type-aware status
```

Projects whose `tsconfig.json` declares `contentMappers` (for example `@vue/content-mapper`) report `TS18068` by default on `tsrs` because external code execution stays off by default. For a trusted repository, opt in through `--type-aware-run-external-code` or `FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE=1`:

```bash
FALLOW_TYPE_AWARE_BACKEND=tsrs fallow dead-code --type-aware --type-aware-run-external-code
```

Fallow forwards `runExternalCode: true` only to the `tsrs` backend API and ignores the opt-in on `typescript-go`. Repository config files (`.fallowrc.json`, `fallow.toml`, `fallow.config.ts`, `package.json`) and MCP tool parameters cannot enable it, so an untrusted checkout cannot authorize its own content mapper. MCP, LSP, Node, and Rust API hosts inherit `FALLOW_TYPE_AWARE_RUN_EXTERNAL_CODE` from their process environment for every trusted root they analyze; VS Code strips it in Restricted Mode and restarts the language server when Workspace Trust is granted. `fallow mutation --typecheck` honors the environment variable (there is no mutation CLI flag). Opted-in CLI one-shot and MCP runs bypass the warm session pool and run a fresh sidecar so custom mappers and non-standard extensions never serve stale evidence, while LSP holds a persistent session (restart the Fallow language server after editing a custom content mapper or a non-standard mapped extension). Audit base-snapshot cache keys isolate opted-in runs from default runs.

tsrs follows TypeScript 7.1, and the 7.1 API differs from 7.0. The sidecar
module `src/backend.mjs` keeps the 7.0 contract for the semantic code:

- `updateSnapshot(changes)` derives each snapshot from the newest one, and a
  disposed snapshot stays alive while it is the newest.
- 7.0 `fileChanges` become 7.1 `fileNotifications`, and every update sets
  `ensurePrograms`, so programs reflect the changed files.
- `getProject(configFileName)` falls back to `getConfiguredProject`.
- A `readFile` callback returns `serverFS.useOS` to read from disk.
- `getSignatureUsage` moves from `project.checker` to `project.languageService`.
  Read it through `signatureUsages`.

The 7.1 AST also differs: a heritage clause holds a `TypeReference` with
`typeName` instead of an `ExpressionWithTypeArguments` with `expression`.

TypeScript 7.1.0-beta makes two more changes, and `src/backend.mjs` handles
both:

- The API moves from `typescript/unstable/sync` to `typescript/sync` (also
  `ast/is` and `fs`). The sidecar imports the new path first and falls back to
  `unstable/`, which TypeScript 7.0 and older tsrs releases still use.
- Compiler options move from `project.compilerOptions` to
  `project.parsedCommandLine.options`. Read them through
  `projectCompilerOptions`.

The beta also drops the deprecated `openProject` request field. Use
`openProjects`.

When the default backend moves to TypeScript 7.1, port the semantic code to
the 7.1 snapshot API and delete the 7.0 emulation in `src/backend.mjs` in the
same change.

The sidecar suite runs on both backends:

```bash
node --test tools/type-aware-sidecar/test/*.test.mjs
FALLOW_TYPE_AWARE_BACKEND=tsrs node --test tools/type-aware-sidecar/test/*.test.mjs
```

tsrs `0.18.0` has no Windows or macOS x64 binaries. Later releases have them.
The backend stays opt-in while tsrs has no stable release. The VS Code
extension bundles only the default backend, so the tsrs backend needs an npm or
CLI install. When the extension runs Fallow
from the project `node_modules`, it uses the `fallow-type-aware` package of the
same install (also from the pnpm store) when its version equals the Fallow
version. Fallow reads the
selection once per process and rejects an unknown or non-Unicode value before
it starts the companion.

## Ownership boundary with tsc and Oxlint

Type-aware Fallow does not emit TypeScript compiler diagnostics or general
typed lint findings. Keep `tsc --noEmit` responsible for compiler correctness.
Keep Oxlint responsible for local lint rules, including unused ECMAScript
`#private` members. TypeScript already reports unused TypeScript `private`
members when the relevant compiler checks are enabled.

Fallow owns the project-wide questions those tools do not answer: why an exact
symbol is reachable, whether a class member is required by an interface or base
class, how a public export crosses package boundaries, which tests are
affected, and where public signatures create coupling. The companion returns
only semantic evidence, completeness, omissions, and stable reason codes. It
never forwards a compiler diagnostic as a Fallow issue.

`fallow mutation --typecheck` uses the same companion with the one-shot
`mutant-typecheck` operation. It compares the error diagnostics of a mutated
file with the original file and returns only the diagnostic codes of new
errors. For a mutant that removes an optional-chaining link or a nullish
fallback (`a ?? b` to `a`), it adds the advisory hint `type-non-nullish` to a `compiles` result when the declared type
of the receiver is never nullish. The hint never changes the status.
`--typecheck=all` sends the same request for the mutants before their tests
run. See
[`mutation-testing.md`](mutation-testing.md).

## Five semantic capabilities

Refine existing dead-code findings conservatively:

```bash
fallow dead-code --type-aware --only-rules unused-export,unused-type \
  --only-rules unused-class-member --format json --quiet
```

Export refinement follows the checker identity through renamed barrels,
generic and conditional types, declaration merging, `import("./module").Type`,
and `typeof import("./module").Value`. Fallow only asks these semantic
questions for exports its normal module graph already considers unused.

An unused type with no reference can still be necessary for declaration
emit. In this example, no file names `Entry`, but the `.d.ts` file of
`game.ts` must import it:

```ts
// schemas.ts
import * as z from "zod/mini";
export interface Entry { label: string }
const entrySchema: z.ZodMiniType<Entry> = z.object({ label: z.string() });
export const status = z.object({ entry: entrySchema });
// game.ts
import { status } from "./schemas";
export class Game { readonly latency = status; }
```

Only the checker knows the result type of a library call, so the syntactic
pass cannot credit `Entry`. The type-aware pass walks the inferred types of
the exported declarations of each file: a variable without an annotation, a
function or method without a return type, a class property without an
annotation, and `export default` of an expression. Declaration emit must
name each project interface of another file that the walk reaches. For
each such interface, the pass adds an evidence item with the role
`declaration-emit` at the holding declaration, and the result is
`confirmed-used`. The client credits the item like any other read, so the
holding file must be reachable. The walk has these limits (each one keeps
the finding):

- It runs only in a project that emits declaration files: `declaration` or
  `composite` in the compiler options, or a `types`, `typings` or
  `exports` `types` entry in the nearest `package.json`.
- A type alias gets no credit. Declaration emit writes the structure of an
  alias that has no export.
- The walk stops at an alias that emit can name (an exported project alias
  or a library alias), and reads only its type arguments.
- A `private` or `#private` class member gets no credit. Declaration emit
  writes it without a type. A `protected` member gets credit.
- The walk reads only the files that import the file of a target type,
  directly or through other files. An inferred type reaches another file
  only through an import.
- The walk stops at the type of a function or a namespace that the code can
  import. Emit writes `typeof g` for it, not its structure.
- The walk reads at most 10,000 types for each file.
- No file names the type, so emit must write it with an import type, for
  example `import("./schemas").Entry`. One `typeToString` call for each
  inferred type looks for that text first, and only a match starts the walk.
  The walk then decides by the exact declaration. A type that emit writes
  through a namespace import (`schemas.Entry`) gets no credit.

Trace one exact exported symbol through aliases and re-exports:

```bash
fallow dead-code --type-aware --trace src/api.ts:Client \
  --format json --quiet
```

Inspect the package API surface and private type leaks:

```bash
fallow dead-code --type-aware --only-rules private-type-leak --format json --quiet
```

Each API-surface entry carries a `signature_fingerprint`, the SHA-256 hash of
the export signature. `fallow audit --brief` compares these hashes for each
published entry point. An entry point is compared when the head, the primary
base, and each inherited base have its complete set. One signature set of all
compared entry points on each side gives `deltas.public_api_changed`. A key
is changed when at least one base (primary or inherited) has the key and the
head fingerprint differs from every base that has it. A
re-export that moves between two compared entry points then keeps its change
visible. `deltas.public_api_signature_coverage` lists the compared, skipped,
and out-of-scope entry points. Each skipped entry names `base` and `head`
reasons and an optional `project`. JS-only `bin` scripts outside every
tsconfig go into `entry_points_out_of_scope`. Declaration files skip with
`declaration-file`, and wildcard `exports` subpaths skip with
`wildcard-subpath`. Entry points that lose entries to the evidence limit skip
with `evidence-limit`. Sides without a signature result skip with
`signatures-unavailable`. The brief keys each export as
`<declaration path>::<exported name>`. A type-namespace key ends in `:type`,
for example `src/a.ts::Handler:type`. A new value beside an unchanged type
then counts as no change. The companion makes the signature text as follows:

- A value export uses the checker text of its type. The checker prints the
  type in full, so a change past the default print length still shows.
- A type alias uses its syntax shape and the checker text of the aliased
  type. The checker text also shows an indirect change, for example a new key
  of a private interface under `keyof`.
- An interface, class, or enum uses its syntax shape only, because the
  checker prints this type as its name.

The syntax shape holds the node kinds, names, and literal text of the
declaration. Comments, whitespace, member separators, function bodies, and
the values of initializers are not part of the shape. An edit of one of these
items thus does not change the fingerprint. A parameter default makes the
parameter optional, so the shape records that a parameter has a default. A
member or parameter without a type annotation adds the type that the checker
infers for it. A new return type of a method body thus changes the
fingerprint. A new value of `this.count` in the constructor also changes it
when `count` has no annotation.

Fallow hashes the checker text as the checker prints it. The checker prints
a type on one line, so only a string or template literal type can hold
whitespace. That whitespace is part of the signature.

The API-surface result also reports each entry point. `data.entry_points`
holds one item for each requested entry point, in request order. A query
without entry points gets one item for each entry point that discovery
finds, sorted by path. An `unavailable` result also holds these items, with
no other `data` field. Each item has these fields:

- `path`: the root-relative path of the file, with `/` separators. For a
  requested entry point, it is the path of the request without `./` and
  empty segments.
- `projects`: the sorted config paths of the owner projects.
- `status` and `reason_code`: `complete` when each owner project is ready and
  loads the file as a source file, `partial` when only some owner projects
  do, and `unavailable` when no owner project does. An entry point without an
  owner project is `unavailable` with `unknown-entry-point`. Otherwise the
  reason is the reason of the first owner project that does not give
  entries. A ready owner project that does not load the file, for example a
  declaration file or a missing file in `files`, gives `unknown-entry-point`.
- `entry_count`: the number of entries that name the entry point, before the
  evidence limit.

The owner projects of an entry point are the selected projects that name the
file in their root files (`files` and `include` of the tsconfig). A project
loads each file that it imports, so this rule keeps a consumer project with
diagnostics out of the status of a library entry point. When no selected
project names the file, the owner projects are the selected projects that
load the file as a source file. When no project does that either, the owner
projects are the selected projects whose program loads the file, for example
a declaration file that a source file imports. Such an owner gives
`unknown-entry-point`. Only the ready owner projects of an entry point make its
entries, also for an entry point that discovery found in another project.
`entries[].entry_point_indexes` holds the sorted indexes of the entry points
that expose the entry. The companion joins two entries that differ only in
these indexes. The `status`, `reason_code`, `truncated` and `omissions`
fields of the result keep their meaning for the whole query.
`fallow inspect` does not show the new fields.

Find exact consumers, affected files, and targeted tests:

```bash
fallow dead-code --type-aware --symbol-impact src/api.ts:Client \
  --format json --quiet
fallow dead-code --type-aware --symbol-impact src/repository.ts:UserRepository.save \
  --format json --quiet
```

The class-method selector resolves the exact exported class and method. It
never chooses between overloads or same-named classes heuristically. Unsupported
or ambiguous targets remain advisory with a stable reason.

Inspect advisory public-signature type coupling without changing the health
score:

```bash
fallow health --type-aware --type-coupling --format json --quiet
```

`fallow health --type-aware` without a section flag also includes type
coupling. The bare `fallow --type-aware` run and combined MCP or Node calls
include type coupling when health runs. On the CLI, when dead code runs in
the same call, the coupling query joins the dead-code companion batch. Each
project then gets one Program build. Combined MCP and Node calls run the
coupling query for health separately and enforce the same completeness policy.
The combined JSON reports the result at
`_meta.health.type_aware.type_coupling`. On the CLI, when dead code runs,
`_meta.dead_code.type_aware.type_coupling` also has it. The bare run has no
`--type-coupling` flag.

A type-coupling result is one report for the whole project, so it can carry up
to 10,000 evidence items. The API-surface query that `fallow audit --brief`
sends for the signature fingerprints of the published entry points has the
same limit. Symbol, impact, and the other API-surface results keep the limit
of 40 items. Above the limit, the report is `partial` with the
`evidence-limit` reason, and `--type-aware-require complete` fails the run.
`symbol-use` has a different rule for a `confirmed-used` result, as the next
paragraph tells.

The coupling scope is the set of public signatures that a package entry point
reaches. For each selected project, the companion reads the nearest
`package.json` above its tsconfig. It takes the `exports`, `types`, `typings`,
`module` and `main` fields, and uses `src/index.ts` when no field is set. It
also takes each `compilerOptions.paths` target that maps the package name.
Each target must map to a TypeScript source file of the project. A
declaration file is not a project source file. A caller that passes entry
points replaces this discovery, and `unknown-entry-point` reports each one
that does not resolve. The summary reports the resolved roots in
`api_entry_point_count`. A project with no resolved root adds its files to
the denominator but no signatures to the graph. The report is then `partial`
with one `no-api-entry-point` omission for each such project, and
`--type-aware-require complete` fails the run. The runtime `entry` setting
does not select an API root.

An application with no package entry point selects its API roots in
`typeAware.apiEntryPoints`. Each item is a project-relative source file or
glob:

```json
{ "typeAware": { "enabled": true, "apiEntryPoints": ["src/api/index.ts"] } }
```

When the list is set, Fallow sends the matching files as the requested entry
points of the coupling query. The companion then does not read `package.json`
or `paths`. A pattern that selects no file is sent as one unresolved entry
point, so the report is `partial` with the `unknown-entry-point` reason. A
pattern that names an existing file selects that file. A glob selects only
TypeScript and JavaScript source files, and no declaration files. The glob
walk skips `node_modules`, hidden folders and the paths of `ignorePatterns`.
The companion protocol accepts 256 entry points for each query. A list that
selects more files fails the coupling query with an error that names the
limit. The setting changes only the coupling scope. The API surface of the
`private-type-leak` rule still comes from the package entry points.

A `symbol-use` result keeps one evidence item for each file that references the
symbol, up to the limit of 40 items. In each file, Fallow keeps a read before a
re-export. `total_evidence_count` gives the number of exact references, and
`truncated` is `true` when the result returns fewer items than that number. A
`confirmed-used` result with truncated evidence stays `complete`, because the
`evidence-limit` reason does not apply to it. Other gaps, for example
`dynamic-member-access`, still make the result `partial`. A negative assertion,
for example `confirmed-no-static-references`, still needs complete evidence.

Fallow credits a use only when a returned evidence item is a read in a reachable
file. When every returned item is in an unreachable file or is a re-export, the
candidate is `retained-abstained` and `partial`. When the companion returns 40
items before path filtering and `truncated` is `true`, the result has the
`evidence-limit` reason. An omitted file can hold a reachable read. A class member with a deciding
contract is the exception: the contract decides, as for a member with no
reference, and the candidate is `contract-preserved`. A deciding contract is
a required contract, an optional hook of a dependency, or a framework
contract. For example, `--production` does not count a test file, and a
library calls `process` of a `WorkerHost` subclass at runtime.

Preview and apply class-member cleanup only when Fallow has complete
closed-world evidence and an exact declaration guard:

```bash
fallow fix --type-aware --dry-run --format json --quiet > plan.json
# Review plan.json before you apply the edits.
fallow fix --type-aware --plan plan.json --format json --quiet
```

### Call evidence for `constant-parameter`

The opt-in `constant-parameter` rule uses the one-shot `call-evidence`
operation when the run has type-aware mode on:

```bash
fallow dead-code --only-rules constant-parameter --type-aware --format json --quiet
```

The static closed-world gate selects the candidates first. The companion never
reads each function of a project. It answers two questions and returns
evidence only. Fallow computes each verdict.

- For a parameter with a default where each call passes an argument: can an
  argument that is not a literal or object literal be `undefined`? When no
  argument can, the default never applies (reason `unused-default`). Syntactic
  mode already reports `unused-default` without `evidence` when each call
  passes a defined literal or object literal.
- For a method of an exported class whose module passes the gate: which calls
  does `getSignatureUsage` resolve, and can each argument be `undefined`? The
  verdicts are `never-passed` and `unused-default`. The finding names the
  method as `Class.method`.

`getSignatureUsage` follows the class and interface hierarchy, so the list of
calls can hold a call that dispatches to an override or to another
implementer. A larger set is safe for both claims: when each call of the
larger set omits a parameter, or passes a value that cannot be `undefined`,
each call of the real set does too. A missing call is not safe. The companion
abstains for a method, with a stable reason, when one of these shapes can hide
a call:

- a decorator on the class or the method, an overload, a generator, a computed
  name, or a read of `arguments`,
- a member of the same name that a base type or an interface from a dependency
  declares, because a framework can call it,
- a member of the same name in a declaration file of a dependency whose owner
  type the class matches, because code of the dependency can receive an
  instance and call it,
- a name that the platform calls, such as `then`, `toString`, `toJSON` or
  `handleEvent`, and a read of `Class.prototype`,
- a reference that is not a call, such as `this.save` as a value or `bind`,
- a reference by name that does not resolve, such as a call on an `any`
  receiver,
- a file outside the program of the class that names the method, such as
  another package of a monorepo or a component template,
- a computed access on a receiver whose type has the method, also on a call
  result or an asserted receiver, or a computed call on an untyped receiver or
  a `Reflect` call when a string literal spells the name,
- a reference to another member of the same name whose owner type the class
  is assignable to. TypeScript types are structural, so code can pass an
  instance as a type that the class never `implements`.

An argument type is evidence only under these rules:

- The project has `strictNullChecks`. Without it, `T | undefined` reads as
  `T`.
- A JavaScript file without `checkJs` gives only the form of the argument,
  such as a literal, an object, a function or `new X()`.
- The check follows the bindings and the object literal members that an
  argument reads, a few levels deep. An assertion (`as T`, `<T>x`, `x!`, not
  `as const`), an `any` value, a `@ts-ignore`, `@ts-expect-error` or
  `@ts-nocheck` comment, a definite assignment or an ambient declaration on
  that path removes the evidence.
- The checker keeps a narrowing across a call, also when a closure writes the
  binding. So a `let`, `var` or parameter that code writes after its
  declaration gives only its declared type, and a compound expression that
  reads such a binding or a member gives no evidence.
- Without `noUncheckedIndexedAccess`, an index read has a type without
  `undefined`, also through the return type of a function. An index read, a
  call result, a destructured binding, and a binding whose value comes from
  one of these give no evidence.
- A narrowing by a user-defined type guard (`x is T`) is a claim, so an
  identifier that a type guard narrows gives no evidence. The tail of an
  optional chain gives no evidence either.
- A bare member read uses the declared type of the member. A class field
  without an initializer is evidence only under `strictPropertyInitialization`,
  and a read of `this.x` in a constructor or a field initializer gives no
  evidence, because the field can still be unset there.

A type does not prove a run-time value. Each such finding carries
`evidence: "type-aware"`, and its explanation says that an `any` value, a cast,
or data from outside the program can break the claim. Type evidence never
overrides an abstain reason of the static gate. Without type-aware mode, the
output of the rule does not change. `_meta.type_aware.call_evidence` counts the
candidates, the findings and each abstention reason.

When a backend does not serve `getSignatureUsage`, each method abstains with
`backend-unsupported`, and only the `unused-default` findings of functions
remain.

The operation builds its own Programs, next to the Programs of the
`semantic-queries` request of the same run, and a semantic session does not
accept it. So an editor session reports only the findings of the rule that the
call facts prove. On the pinned corpus, the P95 marginal CPU time of the
operation was below 5 seconds when the operation was added. On a large monorepo with
many TypeScript projects, it costs about as much as the class-member
refinement.

## Fail-closed behavior

Every candidate has one of five outcomes:

- `confirmed-used`: exact static references exist, or an in-program structural call (`role: "structural-call"`) matched a non-empty project-declared receiver with witnessed flow, so Fallow removes the finding
- `contract-preserved`: an interface or abstract member requires the
  declaration, an override changes inherited behavior, the declaration
  implements an optional hook that a dependency or the platform declares
  (relation `dependency-hook`), or a detected framework contract resolves
  to the exact package declaration, so Fallow removes the syntactic finding.
  This is also true when the only references are outside the reachable scope.
  When the checker shows that only some matching heritage types have the
  member, only those types relate to it
- `confirmed-no-static-references`: every owning project was checked and no
  static references were found, so Fallow keeps the finding
- `retained-unresolved`: the exact declaration or owning project could not be
  resolved, so Fallow keeps the finding
- `retained-abstained`: dynamic behavior, unsafe syntax, incomplete coverage,
  or another known gap prevents a closed-world decision, so Fallow keeps the
  finding

`confirmed-no-static-references` does not prove that a declaration is unused.
Reflection, framework registration, external consumers, and runtime behavior
can still exist beyond the checker-visible world. Existing export and type
removal actions remain automatically applicable only after a complete negative
semantic decision. Class-member findings also require complete evidence
from every owning project, no contract or dynamic gap, and a matching
declaration hash. `fallow fix` reruns the same semantic analysis and verifies
the declaration hash immediately before editing.

Closed-world eligibility is proved over the program the sidecar could see,
which is the program the run parsed. It is therefore not evidence that the run
read every file it discovered, and it does not answer the reachability caveat.
A class-member finding carrying `reachability_caveats` keeps
`auto_fixable: false` even after a `confirmed-no-static-references` verdict
with closed-world eligibility, and `fallow fix` withholds its removal, because
a member whose only call site lives in a file the size guard skipped is absent
from the closed world for exactly the reason it is absent from the syntactic
verdict. Resolve the files named in `workspace_diagnostics[]` and re-run.

The current safety policy abstains for every candidate in a TypeScript project
when configuration, program, syntax, or bind diagnostics make its structure
unsafe. One exception applies under `skipLibCheck`: a duplicate identifier
(TS2300) at the top level of a dependency module `.d.ts` file does not block
when each declaration of that name has the same text. Each declaration then
gives the same meaning. A duplicate with different declarations blocks,
because it can change what a project name resolves to. `tsc` reports neither
case under `skipLibCheck`.

The policy also abstains per candidate for decorators, dynamic computed member
access, optional contracts of the project, accessor pairs, overload sets,
abstract declarations, or a dynamic import that can consume an export without
an exact static property reference. Attached leading comments do not cause
semantic abstention: the query stays `complete` and records `attached-comment`
in `edit_blockers`, so `auto_fixable` and `fallow fix --type-aware` withhold
automatic edits while `--type-aware-require complete` still passes. Under
`--production`, the client sends the reachable production files in
`scope_files` (falling back to unscoped with a warning when the list cannot fit
within the 8 MiB request limit). The sidecar still scans every file in each
TypeScript project so test-only static references remain visible, while
scan-time uncertainties that occur solely in out-of-scope files emit
`out-of-scope-dynamic-behavior`, `out-of-scope-dynamic-member-access`, or
`out-of-scope-virtual-dispatch` in `edit_blockers` instead of downgrading
semantic completeness.

A module request that does not resolve can hide a use from the checker. A
common cause is a workspace package without its build output. The query stays
`complete` and records `unresolved-types` in `edit_blockers`, so Fallow does
not remove the declaration. A declaration without a visible use gets this
blocker in these cases:

- An unresolved request can name the package that holds the declaration. The
  request can be an import, a re-export, a dynamic `import()`, an import type,
  or a `require()` call in JavaScript. It can use the package name, a path into
  the package, a `paths` alias, or a `#` import. A name that no manifest
  declares can be a bundler alias, so it counts for the package that holds the
  importing file.
- A project with an unresolved request reads a class member with the same name
  from a value without a known type.
- A project with an unresolved request holds a class whose base class or
  interface has no known type. Each member of that class gets the blocker.

An unresolved side-effect import and a missing dependency that nothing reads
the member from do not give the blocker.

The query also records these cases in `input_gaps`, in the query result and
in `_meta.type_aware.queries[]`. Each item has a `kind` and a `count`. The
field is absent when the query has no gap. By default, a gap does not change
the status, the assertion or the exit code. See
[What `complete` means](#what-complete-means) for the strict setting.

| `kind` | Query | `count` |
| --- | --- | --- |
| `unresolved-module-request` | `symbol-use` | Unresolved requests that can name the package of the declaration |
| `untyped-member-read` | `symbol-use` | Reads of the member name from a value without a known type |
| `untyped-heritage` | `symbol-use` | Class declarations of the member with a base type that has no known type |
| `untyped-public-signature` | `api-surface`, `type-coupling` | Public exports whose signature reaches an unresolved type |

A `symbol-use` query has gaps only when it found no use. The
`build-output-types` edit blocker is not an input gap, because the types of
the build output are known.

A project that imports a built workspace package reads the declaration files
of its build output. The checker then links a use to the output, not to the
source declaration. The query stays `complete` and records
`build-output-types` in `edit_blockers`. The finding itself can be wrong in
this case, so check the projects that import the package. The blocker applies
when all of these are true:

- A selected project loads declaration files of the package that holds the
  declaration, or of a copy of that package in `node_modules`.
- One of these files is build output. It is a target in `types`, `typings`,
  `main` or `exports`, or it is below the `outDir` or `declarationDir` of a
  selected project. Without such a file, a declaration file counts as output
  when the project does not name it and does not load the source file.
- One of these files contains the name of the declaration.

A project reference that TypeScript redirects to the source gives a normal use
and no blocker. Fallow does not find a use through a second package whose
output contains a bundled copy of the declaration.

An optional member of an interface or base class that a dependency or the
platform declares is a hook: code of the dependency can call it, and that
call is outside the program. For example, a class that `implements` the
`NodeView` interface of `prosemirror-view` keeps `ignoreMutation`. The
relation of such a member is `dependency-hook`, and the result is
`contract-preserved`. A contract file below `node_modules` or a default
library file of TypeScript is a dependency contract. A workspace package is
project code, also when it is outside the analysis root. An optional member
of a project contract keeps the `optional-contract` abstention, because its
callers are in the program.

A class that a library receives without an `implements` or `extends` clause
gets no contract evidence, because TypeScript types are structural and the
pass does not follow each value into library calls. For in-program member calls
through structural interfaces, type literals, type aliases, or generic
constraints, Fallow tests assignability from the class type to the call-site
apparent receiver type. When the receiver is a non-empty project-declared
structural type and project code witnesses a nominal class-to-receiver flow
(including through generic containers or inheriting subclasses), Fallow credits
the call as `confirmed-used` with `role: "structural-call"` and records the
witness site as a `structural-flow` hop. Both the call site and the witness
file must be reachable for the call to credit the finding. When assignability
holds without a witnessed flow, or against an external `.d.ts` interface, an
unrelated class, an object literal, an unproved generic instantiation, or a hit
safety budget, Fallow keeps the finding, abstains with `virtual-dispatch`, and
withholds `closed_world_eligible` and automatic removal. Ordinary semantic diagnostics do
not invalidate an exact declaration match, so Fallow does not request a
separate full semantic diagnostic pass before scanning. Every complete project
scans shared source files in canonical config order, so project order never
changes the verdict. When a project has resolved imports and an unresolved
member read fails to typecheck with TypeScript's error type, Fallow does not
emit a `complete` negative assertion for a matching class member. If no other
project confirms a use or contract, the query abstains with `unresolved-types`
and withholds automatic removal. When that error-typed read occurs only outside
the active `--production` scope, Fallow records the `unresolved-types` edit
blocker instead. The pass also avoids
TypeScript's project-wide global diagnostic pass, which eagerly checks the
whole program without adding confidence to an exact declaration match. Fallow
scopes a literal dynamic import to its resolved module. A non-literal
`import(variable)` can target any local module, so every export candidate in
that owning TypeScript project remains advisory. A namespace object, such as
`ns` after `import * as ns`, `import ns = require()`, `export * as ns` or a
JavaScript `require()`, can read every export of its module. A static member
read of the object, such as `ns.name`, `ns["name"]`, `ns.Type` or a destructure
with literal keys, credits the export that it names. A type such as
`typeof ns` reads no value. Any other use, such as a call argument, an alias,
an `export { ns }`, a rest element or a computed key, records
`dynamic-behavior` for every export that the object can reach, re-exports
included. A literal key that names a nested namespace, such as
`const { inner } = outer`, records it for the exports of that nested module.
A dynamic import, such as `import("./barrel")`, does the same for the module
that it loads. A computed destructure key, such as
`const { [key]: run } = service`, records `dynamic-member-access` as
`service[key]` does. Fallow also abstains when no project can be selected.
If an external framework declaration cannot be attributed to an exact package,
Fallow records `framework-contract-provenance` and keeps the candidate.
Warnings and stable reason codes explain each abstention class.

### What `complete` means

The word `complete` occurs at two levels in `_meta.type_aware`. It answers a
different question at each level. At neither level does it say that the checker
had all types.

### For a program

`projects[].status` is about one TypeScript program. `complete` means that the
program has no structural error: no blocking configuration, program, syntax or
bind diagnostic. A structural error gives the status `unavailable`, and so does a
[Svelte virtual-module export](#svelte-virtual-module-exports).

A module request that does not resolve is not a structural error. The program
stays `complete`, and `projects[].unresolved_requests` records the request. The
object has the total `count`, the count for each cause in `causes`, and at most
five `samples`. It is absent when each request resolves.

A declaration file above the 64 MiB limit of the checker is an exception. When
an unresolved request needs this file, the program gets a blocking diagnostic
that names the file.

### For a query

`queries[].status` is about one question, for example "does a static use of
this export exist?". `complete` means that Fallow could do the full check in
each program that the question needs. It does not mean that no gap exists:
`queries[].input_gaps` records each unresolved type that can change the answer.

- `complete` without `input_gaps`: Fallow found no unresolved type that can
  change the answer.
- `complete` with `input_gaps`: the answer is negative, and an unresolved type
  can hide a use or a part of a public signature.
- `partial` or `unavailable`: Fallow could not do the full check, a project
  with resolved imports failed to typecheck a matching member access, or the
  strict setting below does not accept an input gap. `reason_code` gives the
  cause.

A program with unresolved requests can thus have queries without a gap. These
cases do not give a gap:

- an unresolved side-effect import, for example `import "./styles.css"`
- an unresolved request that cannot name the package of the declaration, for
  example a dependency from the registry that is not installed. An untyped
  read of a class member with the same name is still a gap
- an unresolved type in the declaration files of a dependency, when no public
  signature of the query reaches it
- a `symbol-use` query that found a use or a contract

### Set the strict gate

`typeAware.unresolvedTypes` sets the effect of an `input_gaps` entry from
unresolved module requests:

- `warn` (default): Fallow only records the gap.
- `incomplete`: each query with a gap gets the status `partial` and the reason
  `unresolved-types`. A `symbol-use` result becomes `no-confirmed-use`, and
  Fallow keeps each private type leak that the checker did not confirm. A
  query that was already `partial` keeps its first reason.

In a project with resolved imports, an error-typed member access (including a
callback parameter passed to an error-typed callee) already gives `partial`
with reason `unresolved-types` under both `warn` and `incomplete`, so
`--type-aware-require complete` fails instead of accepting a negative claim.

The `type-aware-require` gate reads the status of the queries, not the status
of the programs. To fail a run when an unresolved type can change an answer,
set both keys:

```json
{ "typeAware": { "enabled": true, "require": "complete", "unresolvedTypes": "incomplete" } }
```

| `require` | `unresolvedTypes` | Effect of a query with a gap |
| --- | --- | --- |
| `best-effort` | `warn` | Fallow records the gap |
| `best-effort` | `incomplete` | The query is `partial`, and no gate fails |
| `complete` | `warn` | The gate passes, and the run adds a note |
| `complete` | `incomplete` | The `type-aware-require` gate fails, and the exit code is 1 |

`--type-aware-require complete` sets `require` for one run. `unresolvedTypes`
has no flag.

The note is `type-aware-unresolved-types` in `gate_outcomes`, with
`status: warn` and `enforced: false`. `observed` is the number of queries with
a gap. A run without `--quiet` also prints the note to stderr. The exit code
does not change. `fallow setup type-aware status` reports the effective
`require` and `unresolved_types`, and its human output warns about this
combination. It runs no analysis, so it reports no count.

Install the dependencies and build the workspace packages before a strict run.
`projects[].unresolved_requests` shows the requests that do not resolve.

## Svelte virtual-module exports

TypeScript-Go's raw project host does not currently expose the virtual
TypeScript modules that Svelte language tooling creates for `.svelte` files.
When project source imports, re-exports, or star-exports named bindings from a
`.svelte` module and the checker cannot resolve those names to declarations,
Fallow marks the semantic project unavailable with
`svelte-virtual-module-exports`. It does not claim complete exact-symbol or
type-coupling evidence for a program that cannot see the component's
module-script exports.

A project can report `complete` even when its TypeScript program excludes
`.svelte` files. Fallow checks member reads in component scripts and templates
during syntactic analysis, including calls through Svelte context. The
`--type-aware` pass can only add evidence from files in the checker program.

Treat `svelte-check` as the framework authority for Svelte compiler
diagnostics. Do not move valid component-owned exports into a `.ts` file solely
to satisfy Fallow. Use `best-effort` to keep the semantic gap advisory, or omit
the type-aware capability for that run. Default-only `.svelte` imports and
named exports backed by real checker declarations remain supported. A complete
framework-aware path remains dependent on a supported TypeScript-Go host seam
that preserves virtual-file identity and source maps.

Use repeatable `--type-aware-project PATH` options when automatic project
selection does not include a consumer project. Every healthy explicit project
is scanned, so a member declared in one referenced package can be confirmed by
a use in another. Paths may point to an ancestor config outside `--root`:

```bash
fallow dead-code --root packages/app --only-rules unused-class-member --type-aware \
  --type-aware-project ../../tsconfig.json --format json --quiet
```

Fallow never searches project `node_modules/.bin` or `PATH` for this executable.
It checks three locations in this order: an explicit `FALLOW_TYPE_AWARE_BIN`
path, a regular non-symlinked sidecar next to the active Fallow executable, and
the `fallow setup type-aware setup` directory. The `fallow` npm launcher, the
Node-API loader, and the VS Code extension resolve a version-matched
`fallow-type-aware` npm package themselves and wire it through
`FALLOW_TYPE_AWARE_BIN`, marked as wrapper-provided. `type-aware status`
reports the resolution path as
`discovery_source`: `environment-override` (user-set `FALLOW_TYPE_AWARE_BIN`),
`npm-wrapper` (companion resolved from `node_modules` by a fallow launcher),
`installed-sibling` (found next to the active executable), or
`setup-directory` (installed by `fallow setup type-aware setup`). Requests, responses, warnings,
candidate counts, project counts, and execution time are bounded. The child
process receives a minimal environment. Relative, missing, and project-local
search-path entries are removed before its Node interpreter is resolved. An
entry whose `node` resolves to Bun is also removed: `bun run` with
`[run] bun = true` puts such an entry first, and the sync API of the backend
needs Node.js. The sidecar itself stops with an error when it runs under Bun. Its
complete process group is terminated on timeout. One request may take up to two
minutes, raised or lowered with `FALLOW_TYPE_AWARE_TIMEOUT_SECS`: a semantic
query costs a whole-program scan, so a very large TypeScript program can need
more time than the default allows. When the limit is reached and
`typeAware.require` is `best-effort`, the run reports the conservative syntactic
findings and records the reason in `_meta.type_aware.warnings` instead of
failing; `complete` still fails the run.

### Fallback when the type-aware pass cannot run

The fallback depends on `typeAware.require` and on the cause:

| Cause | `best-effort` (default) | `complete` |
| --- | --- | --- |
| No sidecar found | Syntactic findings. Kinds the pass can disprove are reported at `warn`. | Exit code 2 |
| Sidecar failed, timed out, or gave a partial result | Syntactic findings at their configured severity | Exit code 2 |

"No sidecar found" means that discovery found no file: no sibling next to the
active Fallow executable, or a `FALLOW_TYPE_AWARE_BIN` path where no file
exists. The kinds that the pass can disprove are `unused-export`,
`unused-type`, `unused-class-member`, `test-only-export` and
`private-type-leak`. The symbol-use query removes the first four when the
checker finds a use. For `test-only-export`, only a use in a reachable file
that is not test-side removes the finding. The API-surface
query keeps only the leak candidates that the checker confirms. The project
asked for the type-aware result, so a finding that the pass could remove does
not fail the `error-severity-findings` gate. The run lowers each `error` rule
of these kinds to `warn`, in the base rules and in `overrides`.

`--fail-on-findings` and `--ci` normally raise every `warn` finding to `error`.
Without a sidecar, the `warn` cap of these kinds wins over that promotion, so
these findings stay `warn` and do not fail the run. Every other `warn` rule is
raised to `error` as usual.

The editor (LSP) also continues with the syntactic findings when no sidecar is
found, but it shows these kinds at their configured severity.

The JSON output of a run without a sidecar keeps `_meta.type_aware.executed:
false` and the warning in `_meta.type_aware.warnings`. `gate_outcomes` of
`dead-code`, `audit` and the bare combined run gets a `type-aware-fallback`
entry with `status: skipped` and `enforced: false`. A sidecar that starts and
then fails is a different case: the run keeps the configured severities and
adds no `type-aware-fallback` entry.

A `dead-code` run that falls back does not save a baseline. With
`--save-baseline` or `--save-regression-baseline`, it exits with code 2 and
writes no file. A baseline from such a run records the syntactic mode, so each
later run with a working sidecar refuses it. To save a syntactic baseline on
purpose, pass `--no-type-aware`.

## Output and integration contract

The first stable semantic wire contract is version 6. Earlier development
protocols are intentionally rejected rather than maintained as hidden
compatibility paths. Future breaking wire changes require a new protocol
version, an explicit compatibility decision, generated contract updates, and
the normal semver review described in
[`backwards-compatibility.md`](backwards-compatibility.md).

Type-aware runs default the opt-in `private-type-leak` rule to `warn` when the
config leaves it unset, because semantic confirmation makes the findings
trustworthy. Every surface applies this default through
`ResolvedConfig::apply_type_aware_rule_defaults`: the CLI commands, the API
and the language server. An explicit `"private-type-leak": "off"` in `rules` always wins
and disables the findings entirely, type-aware or not. When the rule is off,
hosts also skip the API-surface semantic capability request, so the sidecar
performs no API-surface work for a rule whose findings would be discarded.

Private-type-leak
reconciliation sends only Fallow's bounded candidate set and receives stable
candidate IDs. A complete response may remove an unmatched syntactic candidate.
If project selection or an entry point is incomplete, the response is partial
and Fallow retains every unconfirmed candidate. The sidecar never turns an
unexpected backend or programming failure into an `unsupported-syntax`
abstention.

Protocol version, sidecar version, backend version, selected configs,
per-project status, per-candidate decisions, contract evidence, outcome counts,
guarded-fix eligibility, abstention reasons, warnings, total elapsed time, and
project setup, diagnostics, and symbol-scan timings are recorded under
`_meta.type_aware` in JSON output. Each selected project constructs one Program.
Symbol use, trace, and impact queries share one batched source traversal per
Program. Editor sessions retain one root-bound Program across saved snapshots,
apply source changes incrementally, and fully invalidate on TypeScript, Fallow,
package, lockfile, or declaration-resolution changes. Audit head and base
remain isolated. The command's top-level `elapsed_ms` includes the semantic pass. Human,
compact, markdown, JSON, grouped JSON, and SARIF preserve the semantic analysis
identity or a bounded provenance summary.

Combined analysis, audit, MCP, LSP, VS Code, the Rust API, and Node bindings use
the same wire protocol. The VS Code package bundles the companion and
its TypeScript runtime, and passes it to each Fallow child process. A
version-matched project companion takes its place for a project-local Fallow.
CI integrations install the matching optional package.
Baseline and regression comparisons include semantic mode identity so a
syntactic run is never silently compared with a type-aware run.
The identity also records the completeness of the run that saved the file.
A code change can make the semantic result `partial` or `unavailable`, so the
dead-code baseline (`--baseline`) ignores completeness when it matches
findings: the run reports each new finding. When the run is less complete than
the saved run, the run can miss findings that the file holds. Then
`--fail-on-stale-baseline` does not run, and `fallow config baselines prune` refuses
the file. Regression baselines, health trend snapshots, impact history and the
audit base still require the same completeness, because they compare whole
results. Use `--type-aware-require complete` to fail a run whose result is
incomplete.

`fallow audit --gate new-only` compares base and head under one semantic
identity when both sides resolve the same one. When they cannot be compared
(changed tsconfigs between base and head, a sidecar available on only one
side, or differing incomplete-query omissions), the audit does not fail.
It falls back to the identity-independent syntactic key sets captured before
refinement on each side and prints a warning naming the cause. Type-aware
refinement still applies to head findings; findings that exist only because of
semantic evidence stay advisory for that run, and a genuinely new syntactic
finding still gates. To keep the audit gate fully syntactic while
`typeAware.enabled` stays on for cleanup commands, set `audit.typeAware: false`
in config. The global `--no-type-aware` flag forces any single run syntactic;
precedence is CLI flags, then `FALLOW_TYPE_AWARE`, then `audit.typeAware`, then
`typeAware.enabled`.

When no semantic query is needed, the companion is not started.
`_meta.type_aware.executed` is `false`, companion provenance is omitted, and the
deferred analysis identity avoids inventing a concrete TypeScript project hash.
`--type-aware-require complete` turns an
incomplete semantic result into an analysis error after the conservative result
has been produced; the default `best-effort` policy keeps it advisory.

## Implementation boundaries

The native integration has four explicit layers:

- `manifest` owns generated protocol constants.
- `client` builds bounded queries, validates responses, plans a narrow result
  delta, and commits that delta only after every requested capability validates.
- `transport` owns trusted discovery, one-shot process IO, and persistent
  session lifecycle.
- `session` owns revisions, file invalidation, one bounded restart, and
  cancellation behavior.

The sidecar keeps protocol parsing separate from semantic work. Project state
owns TypeScript config closure and diagnostics, graph algorithms own
deterministic traversal primitives, `symbol-impact` owns reverse module closure
and targeted-test provenance, and `type-coupling` owns public-signature
coupling metrics and cycles. The semantic coordinator shares one indexed symbol
traversal across use, trace, and impact without absorbing capability-specific
graph algorithms. A failed semantic batch cannot partially mutate Fallow
results. Cleanup after a failed refinement may remove only candidates that were
created solely for semantic verification.

## Deferred scope

These items are out of scope for the current implementation. Each item needs
its own product decision and measured evidence before work starts.

- Program sharing between processes. Each CLI command and each editor session
  owns its own Program. Separate VS Code or CLI processes do not share a
  Program. Fallow does not start a global daemon by default. A shared process
  needs an explicit product and latency decision first.
- A disk cache for Programs. A Program lives only for one command or one
  editor session. The companion writes no Program state to disk, so a new run
  always builds a new Program.
- LSP sessions for more than one root. The language server binds one semantic
  session to the first workspace root.
- Package and workspace rollups for class-method impact. Method impact reports
  direct consumers, affected files, and targeted tests only.
- Selectors for computed members, accessors, and individual overloads. The
  class-method selector abstains for these targets with a stable reason.
- Framework contracts from decorators, dependency injection containers,
  manifests, or runtime registration. A contract must name an exact package
  and heritage symbol. A decorated declaration without such a contract stays
  an abstention and is never auto-fixable.
- Idle eviction and a broader memory policy for editor sessions. This work
  needs measured data from large workspaces first.
- Cancellation of an in-flight TypeScript checker request. A cancelled owner
  rejects new requests and does not restart the companion. The protocol has no
  message that stops a checker request that already runs.

## Corpus adjudication and release gate

The local corpus ledger uses schema version 2. Project-level feature buckets are
copied into `suggested_feature_buckets` only as review prompts. A reviewer must
record the buckets that genuinely apply to each candidate in
`adjudicated_feature_buckets`; suggestions never contribute to the GO gate.

The corpus uses clean worktrees at exact public refs and does not create or
reuse fixture-local `node_modules`. The fixtures resolve packages only from
the pinned set in `benchmarks/type-aware-corpus-dependencies`. A change of the
root dependencies therefore does not change the corpus evidence.

Module resolution reads the `node_modules` of every ancestor directory. A
fixture inside the repository would also see each root package and each
package that the flat root install hoists. For this reason, each artifact
directory has a corpus home outside the repository, in the temporary directory
of the system. The name of the home comes from a hash of the absolute path of
the artifact directory. The home holds these items:

- The pinned set, installed with `pnpm install --frozen-lockfile`. The install
  runs again only when the tracked set, the platform or the architecture
  changes.
- A copy of the sidecar runtime in `sidecar-<digest>/`, named by its content.
  The copy has no `node_modules`, so the sidecar resolves TypeScript from the
  pinned install. The read scope of the checker covers that install and no
  other `node_modules`. A run with a non-default backend keeps the sidecar at
  `--sidecar-bin`, because the pinned set holds only the default backend.
- The prepared fixtures in `fixtures/` and the supplemental Vitest fixture in
  `supplemental/vitest`.

`prepare` and each command with `--sidecar-bin` create the home. Any ancestor
dependency root other than the home is rejected. The published provenance
names the tracked set, with hashes of its `pnpm-lock.yaml` and of the
installed package manifests and type declarations. The `node_modules/...`
paths of the records are relative to the install.

The pinned set holds TypeScript, the type packages of the fixture `types`
options and the packages that the reviewed evidence resolves. Its
`typescript` version must equal the version of the sidecar. A change of the
set can change the evidence, so change it only with a corpus regeneration.
A program without its type packages fails with blocking diagnostics. Dependabot
does not update the set.

Discovery records the
manifest, release binary, full sidecar runtime, TypeScript installation,
platform, fixture commits, and dependency provenance. Partial runs must use a
separate output directory, so they cannot overwrite canonical publication
artifacts.

Before `prepare`, run `npm run type-aware:corpus -- fetch-fixtures`. The
command clones each missing repository at the `fixture` path from
`benchmarks/type-aware-corpus.json` and fetches its exact `ref` with depth 1.
A fixture that already holds its ref stays as it is. `prepare` creates clean
worktrees from these clones; it does not download missing repositories. Use
the corpus manifest pins, which can differ from the general benchmark pins.

Accuracy metrics use the exact baseline class-member cohort. Discovery stores
its decision counts in `baseline_type_aware` and validates global `type_aware`
counters against all semantic decisions plus capacity omissions. A missing
baseline decision fails discovery, including when request capacity prevented
that decision. The denominator must not shrink to the queried subset.
Zero-control projects must emit no findings in either pass.
Findings added only by the semantic pass require a complete negative decision
and are recorded separately in `semantic_only_promotions`. They are excluded
from confirmation and retention claims in the baseline ledger. These records
do not establish independently reviewed accuracy for promoted findings.

The evidence phase executes the exact `--sidecar-bin` artifact recorded during
discovery. It does not import semantic implementation modules from the current
workspace. The ledger records the sidecar hash, protocol version, and digests of
the complete request and normalized response sets. Raw bounded stdout and
stderr are retained under the local corpus artifact directory for auditability.
A contract declaration can be in a type package, for example when a class
implements an interface of `@types/node`. The ledger then records the path as
`node_modules/...` relative to the workspace dependency root, and the file must
exist. The TypeScript lib files are only in the platform package of the native
compiler, so such a path names the platform. Publication verification already
binds the platform. Candidate declarations and uses must be in the fixture.
Ledger verification recomputes both digests from the pinned requests and stored
raw responses. A hash mismatch, malformed or oversized response, missing query
result, duplicate query identity, invalid source location, timeout, or non-zero
sidecar exit fails the evidence phase.

```bash
npm run type-aware:corpus -- prepare
npm run type-aware:corpus -- focused \
  --sidecar-bin tools/type-aware-sidecar/fallow-type-aware.mjs
npm run type-aware:corpus -- discover \
  --sidecar-bin tools/type-aware-sidecar/fallow-type-aware.mjs
npm run type-aware:corpus -- measure \
  --sidecar-bin tools/type-aware-sidecar/fallow-type-aware.mjs
npm run type-aware:corpus -- evidence \
  --sidecar-bin tools/type-aware-sidecar/fallow-type-aware.mjs
```

Review the pinned source and evidence for every confirmed use, every
contract-preserved candidate and every known-unused negative. `review-packets`
writes one packet for each project to `target/type-aware-corpus/review/`. Each
packet holds the review criteria, the output format and the source lines around
every declaration, use and contract.

Give each packet to two or more reviewers who work separately. Each reviewer
writes `<reviews>/<project>/<reviewer>.json` with a verdict for every record.
`record-reviews --reviews <reviews>` then writes the independent reviews, bound
to the current candidate-set and evidence digests, to
`benchmarks/type-aware-adjudication.json`. It also writes a feature override for
each confirmed use where all reviewers give the same allowed bucket. The command
fails on any rejection. To keep a rejected record, write its reason in
`<reviews>/overrule.json`. The decisions file then lists that record under
`overruled_rejections`. `adjudicate` applies the decisions; it does not perform
the source review.

```bash
npm run type-aware:corpus -- review-packets
npm run type-aware:corpus -- record-reviews --reviews <reviews>
npm run type-aware:corpus -- adjudicate
npm run type-aware:corpus -- verify-ledger
npm run type-aware:corpus -- supplemental \
  --sidecar-bin tools/type-aware-sidecar/fallow-type-aware.mjs
npm run type-aware:corpus -- capabilities \
  --sidecar-bin tools/type-aware-sidecar/fallow-type-aware.mjs
npm run type-aware:corpus -- summarize \
  --sidecar-bin tools/type-aware-sidecar/fallow-type-aware.mjs
npm run type-aware:corpus -- verify-publication \
  --sidecar-bin tools/type-aware-sidecar/fallow-type-aware.mjs
```

`release-check` keeps the tracked evidence current between regenerations. It
runs in `release-validation.yml`, so it gates each release and runs every
week. It runs `prepare`, `discover`, `evidence` and `adjudicate` with the
release candidate on macOS arm64. It fails when the confirmed and
contract-preserved records no longer match the checked-in reviews, when a
project loses all its candidates, or when the candidate count drops by more
than a fifth from the tracked evidence. The reviewed records name the
TypeScript platform package in their contract paths, so the check runs on the
platform of the tracked evidence. The only fix for a drift failure is to
regenerate the gate.

The age of the evidence is not a gate. Evidence from an older Fallow version
stays valid while `release-check` passes.
`benchmarks/type-aware-corpus-freshness.json` holds only `schema_version`,
and the script tests reject any other key, such as an age limit or a waiver.

The summary reports the marginal runtime overhead for information only. It
is not a gate, because the load of a shared machine moves the measured value
more than a change to the analyzer does. The CPU overhead is the CPU time of
the process tree, user plus system time of Fallow, the sidecar and the
TypeScript process, for each measured baseline and refined pair. The summary
also gives the wall-time overhead. The runner
samples the process tree every 100 ms and keeps the highest CPU time of each
process, so a process that exits keeps its last sample. On macOS the sample
comes from `ps`, on Linux from `/proc/<pid>/stat`. Windows has no sample, and
there the CPU value is the wall time.

Use `--project` only with a non-canonical `--out-dir` for iteration. The
publication gate requires the complete manifest, repeated normalized output,
complete paired measurements, source-current evidence, checked-in review
decisions, independent signoff, and explicit accuracy, abstention, and memory
thresholds. Generate the runtime-bound supplemental and capability
artifacts before the summary. The publication verifier rejects drift in the
tracked evidence, summary, supplemental smoke, and capability proof. The
supplemental command
materializes the exact pinned Vitest commit without a fixture-local dependency
install, records the approved workspace dependency root and lockfile hash,
reruns it twice, and binds its canonical candidate sets to the independently
reviewed set. Publication verification repeats that clean supplemental run
instead of trusting stored hashes.

The gate reports safe confirmation yield and independently adjudicated truth
coverage. It does not claim corpus-wide recall: retained candidates without
independent truth remain `indeterminate` and are excluded from adjudicated
accuracy metrics.

The summary reports two yields. `confirmation_yield` is the share of all
candidates that are correctly confirmed as used. The gated
`checked_confirmation_yield` excludes candidates that the sidecar does not
resolve because of `blocking-diagnostics`. Blocking diagnostics have two
causes in the corpus:

- Missing dependencies. The corpus does not install fixture dependencies, so a
  project that imports a package or type definition outside the Fallow
  workspace cannot type-check.
- TypeScript 7 configuration incompatibility, for example
  `moduleResolution=node10` or `baseUrl`, which TypeScript 7 removed.

When `blocking-diagnostics` blocks a project, the sidecar adds up to 5 entries in
`projects[].blocking_diagnostics`. Each entry holds `kind`, optional `file` and
`line`, `code`, and `message`. The sidecar sorts project-local errors first, then
sorts by stage (`config`, `program`, `syntactic`, `bind`). Human output prints
these entries below the action line. This exposes errors that `tsc --noEmit`
hides, such as bind errors in project `.d.ts` files under `skipLibCheck`.

These candidates measure the fixture environment, not semantic ability. A ratio that excludes them rises when more
projects block, so two more gates apply:

- `maximum_blocking_diagnostics_share` bounds the share of blocked candidates.
- `minimum_checked_candidates` requires a minimum count of checked candidates.

The summary also lists each blocked project with its program configurations
and the share of candidates without type evidence (abstained or unresolved).

Each project role comes from the intent of the project, not from its current
output. An `accuracy-core` project has internal class members where syntactic
analysis has known gaps. A `zero-control` project exposes its class members as
public API by design, so it must report no candidates. Vue Core is a
zero-control because each package declares `"./*": "./*"` in `exports`, which
makes every module a public entry under Node subpath rules.

A manifest project can set `ignore_patterns` with an `ignore_reason`. Both
corpus runs then use a Fallow config with these `ignorePatterns`, the discovery
identity records the patterns, and the summary lists them with the reason. Use
this only for paths that are public API through a channel that no package
manifest declares. Zod is the example: the `build:deno` script copies `src` to
`deno/lib` for `deno.land/x`, so the class members in `deno/lib` are public,
but the package `exports` do not name them.

A manifest project can also set `entry` with an `entry_reason`. Both corpus
runs then add these files as entry points, and the summary lists them with
the reason. Use this only for entry files that a build script names and that
no Fallow plugin reads. TypeScript is the example: `Herebyfile.mjs` bundles
`src/tsc/tsc.ts` and the other shipped programs, and the package manifest
names only the built `lib` output. Without these entries, no file under `src`
is reachable, and the project reports no candidates.

Feature-bucket value requires two separate candidates that are both manually
classified as used and correctly confirmed by semantic refinement. The two
candidates must provide explicitly adjudicated evidence for distinct buckets.
A single candidate tagged with multiple buckets does not satisfy the gate. The
current compact result is in
[`benchmarks/type-aware-corpus-summary.md`](../benchmarks/type-aware-corpus-summary.md),
with source coordinates and provenance in
[`benchmarks/type-aware-corpus-evidence.json`](../benchmarks/type-aware-corpus-evidence.json).
An additional clean Vitest smoke is recorded in
[`benchmarks/type-aware-supplemental-smoke.json`](../benchmarks/type-aware-supplemental-smoke.json).

Reflection, decorators, dependency injection, destructuring, dynamic computed
property access, and framework runtime registration can remain invisible to the
checker. These cases stay visible as findings. Without `--type-aware`, the
sidecar is never discovered or started and existing output is unchanged.
