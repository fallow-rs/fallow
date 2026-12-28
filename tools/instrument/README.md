# @fallow-cli/instrument

Coverage instrumentation for JavaScript and TypeScript, with optional wall-time
sampling per function. It is a native Node.js package.

Use `@fallow-cli/instrument` when you want wall-time sampling per function, for
example with `@fallow-cli/beacon`. Use
[`oxc-coverage-instrument`](https://github.com/fallow-rs/oxc-coverage) when you
need coverage without wall-time sampling, or when you need its adapters,
reports, remap functions, or WebAssembly.

`instrument` accepts each option of `instrument` in `oxc-coverage-instrument`
0.26.0, plus `wallTime`. Without `wallTime`, the code, the coverage map, the
coverage hash, and the source map are byte-identical to the output of
`oxc-coverage-instrument` 0.26.0.

## Install

```bash
npm install --save-dev @fallow-cli/instrument
```

The package needs Node.js 22 or later. It also loads in Bun.

npm installs one prebuilt native binary for your platform through an optional
dependency. Supported platforms are macOS (`arm64`, `x64`), Linux glibc
(`arm64`, `x64`), Linux musl (`arm64`, `x64`), and Windows (`arm64`, `x64`).
There is no WebAssembly build.

## Usage

```js
import { instrument } from "@fallow-cli/instrument";

const { code, coverageMap, coverageHash, sourceMap } = instrument(
  source,
  "/repo/src/cart.ts",
  {
    sourceMap: true,
    stripTypescript: true,
    wallTime: { sampleRate: 0.01 },
  },
);
```

The package exports the functions `instrument(source, filename, options?)`,
`applyCounters(coverageMap, coverageHash, counters)`, and `coreVersion()`. It
also exports the enums `CompatProfile`, `CounterSet`, `CoverageMapStorage`, and
`InstrumentSourceType`, and the string `__napiBindingTarget`, which the
generated loader sets. The interfaces in `index.d.ts`, for example
`InstrumentOptions` and `InstrumentResult`, exist as types only.

`coverageMap` and `sourceMap` are JSON strings. `coverageHash` is the hash that
the instrumented code stores as `hash` on the runtime coverage object.
`index.d.ts` describes each option. The `wallTime` option accepts
`boolean | { sampleRate?: number }`. An unknown option is an error. A property
with the value `undefined` counts as absent.

At runtime, sampled calls write wall-time totals to
`globalThis.__fallow_wall_time__`. `@fallow-cli/beacon` reads this data when you
use `withWallTime` from `@fallow-cli/beacon/wall-time`, or when you pass
`captureWallTime: true` to `createNodeBeacon`.

## Migration from `oxc-coverage-instrument`

`oxc-coverage-instrument` 0.25.0 and later do not have the `wallTime` option. If
you used `wallTime` with `oxc-coverage-instrument` 0.24 or older, change the
import specifier to `@fallow-cli/instrument`. The options and the shape of the
result stay the same.

These differences apply:

- The option `functionIdentityOverlay` does not exist in this package, so it is
  an error.
- The Vitest, Karma, and Babel adapters, the reports, and the remap functions
  are not in this package. They stay in `oxc-coverage-instrument`.

## Use together with `oxc-coverage-instrument`

Two instrumenters give a function the same name and the same `fnMap` id only when
they contain the same version. `coreVersion()` returns the version of
`oxc_coverage_instrument` in this package. `oxc-coverage-instrument` does not
export its version or its `package.json`, so read the file next to its entry:

```js
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import { coreVersion } from "@fallow-cli/instrument";

const entry = createRequire(import.meta.url).resolve("oxc-coverage-instrument");
const { version } = JSON.parse(readFileSync(join(dirname(entry), "package.json"), "utf8"));
if (version !== coreVersion()) {
  throw new Error(`oxc-coverage-instrument ${version} does not match ${coreVersion()}`);
}
```

## Compact browser coverage

Two options reduce the size of instrumented browser bundles:

- `counters`: `'all'` (default) adds statement, function, and branch counters.
  `'functions'` adds function counters only and leaves `statementMap`,
  `branchMap`, `s`, and `b` empty. Combining `counters: 'functions'` with
  `reportLogic: true` or `trackOptionalChainBranches: true` is an error.
- `coverageMapStorage`: `'inline'` (default) embeds the full coverage map in
  the instrumented code. `'external'` emits only `path`, `hash`, and the
  counters into `globalThis.__coverage__[path]`. Keep `coverageMap` and
  `coverageHash` from the `instrument` result.

Use `applyCounters(coverageMap, coverageHash, counters)` to turn a runtime
external counter object back into an Istanbul `FileCoverage` JSON string:

```js
import { applyCounters, instrument } from "@fallow-cli/instrument";

const { code, coverageMap, coverageHash } = instrument(source, "/repo/src/cart.ts", {
  counters: "functions",
  coverageMapStorage: "external",
  stripTypescript: true,
});

// After running `code`, serialize `globalThis.__coverage__["/repo/src/cart.ts"]`.
const fileCoverageJson = applyCounters(coverageMap, coverageHash, countersJson);
```

`applyCounters` rejects a mismatched `hash`, a mismatched `path`, a missing `f`
array, or a counter count that does not match `coverageMap`. It replaces the
counts on `coverageMap`. To combine several runtime objects for one file, call
`applyCounters` once per object and merge the resulting maps (for example with
`mergeCoverageMaps` from `oxc-coverage-instrument`).

`wallTime` cannot be combined with `coverageMapStorage: 'external'`, because
wall-time readers need `fnMap` at runtime. `wallTime` works with
`counters: 'functions'` when `coverageMapStorage` is `'inline'`.

## Wall-time sampling

Set `wallTime: true` to sample 1 in 100 calls of each function. Set
`wallTime: { sampleRate }` for a rate in `(0, 1]`. The stride is
`1 / sampleRate`, rounded to the nearest integer.

- An unsampled call checks an inline countdown. It does not read a clock or
  allocate an object.
- A sampled call adds to monotonic totals in
  `globalThis.__fallow_wall_time__[path]`. The entry has the path and the hash of
  the coverage object, and `f` has the ids of its `fnMap`:

```js
globalThis.__fallow_wall_time__["/repo/src/cart.ts"] = {
  path: "/repo/src/cart.ts",
  hash: "a14bc40e2732e0a7",
  sampleRate: 0.01,
  sampleEvery: 100,
  f: {
    0: { samples: 3, totalMs: 4.5, selfMs: 1.5, maxTotalMs: 2.1, histogram: [/* 16 counts */] },
  },
};
```

- `totalMs` is the time from the start of the function body to the return or the
  throw. For an `async` function it continues until settlement, except for a
  `return` in a `finally` block and for a returned value whose `then` is a getter.
- `selfMs` excludes nested sampled calls, also in other files, and the time that
  the function waits in an `await`. An `async` function with `for await` or
  `await using` records `0`.
- `histogram` counts the sampled calls by total time. Bucket `0` is below 0.25 ms,
  bucket `k` is `[2^(k-3), 2^(k-2))` ms, and bucket `15` is 4096 ms or more.
- Generators and functions with an ignore pragma have no wall time. A body also
  has none when one of its top-level function declarations has the name of a
  parameter, a `var` or another function declaration. A body that has a top-level
  function declaration and a direct `eval` call also has none.
- The generated helpers are named `cov_<hex>_<suffix>`, for example
  `cov_2cd1f6_rec`. They are visible in stack traces and CPU profiles.

### Effects on the program

Sampling keeps thrown errors and rejection reasons. An unsampled call returns the
original value. These effects of a sampled call are visible:

- A sampled `async` function can settle later, so the order of callbacks can
  change.
- A sampled call of a non-async function that returns a plain `Promise` returns a
  new promise. An identity comparison with a cached promise then fails.
- The new promise reads the `then` property of the resolved value again. If the
  value got a `then` method after the original promise fulfilled, the new promise
  follows it and the result is different.
- The original promise counts as handled, and the new promise needs its own
  rejection handler. If the program ignores the return value and handles only the
  original promise, the runtime reports an unhandled rejection. By default,
  Node.js then stops the process.

A non-async function measures until settlement, and returns a new promise, only
when all these conditions are true:

- The value is a real promise with the prototype of the global `Promise`. A
  subclass instance, a proxy, a custom thenable and a promise of another realm do
  not qualify.
- The value has no own property. An enabled `async_hooks` hook with an `init`
  callback adds one. In Node.js 23 and earlier, active `AsyncLocalStorage` has the
  same effect.
- The `return` is not in the `try` or `catch` block of a statement that has a
  `finally` block, and it does not follow a `using` declaration in the same scope
  or in a scope around it.

Each other call measures until the return and returns the original value. A promise
that never settles gives no sample.

## Build from source

Run these commands in `tools/instrument` in the
[`fallow-rs/fallow`](https://github.com/fallow-rs/fallow/tree/main/tools/instrument)
repository:

```bash
npm ci --ignore-scripts
npm run build
```

## Source of the code

The wall-time code comes from `crates/fallow_coverage_extensions` in
[fallow-rs/oxc-coverage](https://github.com/fallow-rs/oxc-coverage/tree/v0.24.0/crates/fallow_coverage_extensions)
at tag `v0.24.0`. It uses the public extension API of the crate
`oxc_coverage_instrument`.

The versions of `oxc_coverage_instrument` and Oxc in `Cargo.toml` and the version of
the development dependency `oxc-coverage-instrument` in `package.json` change
together. `npm test` compares the two packages.

## License

MIT
