# fallow_coverage_extensions

The Fallow extensions of
[`oxc_coverage_instrument`](../oxc_coverage_instrument/README.md):

- per-function wall-time sampling, and
- the `x_fallow_functionMap` identity overlay.

This crate is not published to crates.io. It will move to the Fallow repository.
Until then, the `oxc-coverage-instrument` command and the npm package use it from
this workspace.

The crate uses only the public API of `oxc_coverage_instrument`. It implements
the `InstrumentExtension` trait, which that crate has behind its `ast-api`
feature. The instrumenter does not depend on this crate.

## Usage

`instrument` and `instrument_program` are the entry points of
`oxc_coverage_instrument` with one more argument, the options of the extensions.

```rust
use fallow_coverage_extensions::{ExtensionOptions, WallTimeOptions, instrument};
use oxc_coverage_instrument::InstrumentOptions;

let extensions = ExtensionOptions::default()
    .with_wall_time(Some(WallTimeOptions::default()))
    .with_function_identity_overlay(true);
let source = "function add(a, b) { return a + b; }";
let result = instrument(source, "add.js", &InstrumentOptions::default(), &extensions)?;

let overlay = result.coverage_map.x_fallow_function_map.expect("the overlay is on");
assert!(overlay["0"].id.starts_with("fallow:fn:"));
assert!(result.code.contains("__fallow_wall_time__"));
```

With the default `ExtensionOptions`, the code and the coverage map equal those of
`oxc_coverage_instrument`.

`ExtensionError::InvalidWallTimeSampleRate` reports a sample rate that is not a
finite number in `(0, 1]`, or that has a stride above `i32::MAX`. The stride is
`1 / rate`, rounded to the nearest integer.
`ExtensionError::Instrument` holds each error of the instrumenter.

The `typescript` feature, a default feature, enables the feature of the same name
in `oxc_coverage_instrument`.

## Function identity overlay

Set `with_function_identity_overlay(true)` (npm: `functionIdentityOverlay`) to
attach an `x_fallow_functionMap` to the coverage map. The overlay carries a
`fallow:fn:<8 hex>` identity per function,
keyed by the same ids as `fnMap`, computed as
`SHA-256(path + name + decl.start.line + "function")` truncated to the first 4
bytes. That is bit-equal to `fallow_cov_protocol::function_identity_id`, so
consumers can join the overlay against V8 dumps, Istanbul ingesters, and
source-mapped findings without recomputing.

Renaming a function or moving it to another line changes the id; column-level
edits on the same line do not. Columns survive on the overlay's `decl` and `loc`
fields for display and same-line disambiguation, but are excluded from the hash
so producers observing the same function at different positional fidelity agree
on the id.

This is not part of Istanbul. Standard consumers ignore `x_`-prefixed fields,
and with the option off the coverage map has no overlay. When an
`inputSourceMap` is consumed the overlay still references pre-remap positions,
so a consumer that remaps downstream must recompute identity against the
post-remap positions. The remap does not change an identity. It keys the overlay
by the ids of the remapped `fnMap` and removes the identities of dropped
functions. When merged functions have different identities, it removes the
overlay of that file.

The path enters the hash verbatim from the `filename` argument. `./app.js`,
`app.js`, and `/abs/repo/app.js` all hash differently, so callers that need
stable ids across tools must normalize paths before instrumentation. Pick one
canonical form per project, typically a workspace-root-relative POSIX path.

## Wall-time sampling

Set `with_wall_time(Some(WallTimeOptions::default()))` (npm: `wallTime: true` or
`wallTime: { sampleRate: 0.01 }`) to add wall-time sampling to each eligible
function. The list below gives the functions that the extension skips.

- Unsampled calls check an inline `Int32Array` countdown. They do not read a
  clock or allocate an object.
- Sampled calls write monotonic totals to
  `globalThis.__fallow_wall_time__[path]`. Each entry holds `{ path, hash,
  sampleRate, sampleEvery, f }`. Each `f[id]` holds `{ samples, totalMs,
  selfMs, maxTotalMs, histogram }` under the `fnMap` id of the coverage object.
  That object is in the global coverage variable that
  `InstrumentOptions::coverage_variable` selects, `__coverage__` by default.
- `histogram` is an array of 16 monotonic call counts by total wall time.
  Bucket `0` counts calls below 0.25 ms. Bucket `k` counts calls in
  `[2^(k-3), 2^(k-2))` ms. Bucket `15` counts calls of 4096 ms or more.
- Nested synchronous calls subtract child time from the parent `selfMs`. This
  works inside one file and across files.
- An `async` function measures `totalMs` until settlement (fulfilled or
  rejected) and excludes awaited idle time from `selfMs`. It preserves return
  values, rejection reasons, and unhandled-rejection events. A sampled call can
  settle later, so the order of callbacks can change. The measurement includes
  the cleanup of `finally` blocks, iterators and `using` resources, and does not
  delay it. A `return` in a `finally` block, and a returned value whose `then` is
  a getter, do not extend `totalMs` until settlement.
- A non-async function that returns a plain `Promise` can measure `totalMs` until
  settlement. A sampled call then returns a new promise. See
  [Non-async functions that return a `Promise`](#non-async-functions-that-return-a-promise).
- The extension skips generators (`function*`, `async function*`) and
  ignored functions. It also skips bodies whose top-level function declarations
  collide with a parameter, a `var`, another top-level function declaration, or
  a function declaration in a nested block. It also skips a body that has a
  top-level function declaration and a direct `eval` call.
- An `async` function that uses `for await` or `await using` records `totalMs`
  and `0` `selfMs`.

The wrappers and the helpers have no semantic data. `instrument_program` with
wall-time sampling thus returns the scoping of a new semantic pass. Discard each
scope, symbol and reference id of the earlier scoping, also when a value is
equal to a new id. A file with an ignore-file hint is the exception: the program
does not change, and the function returns the scoping of the caller.

### Non-async functions that return a `Promise`

A sampled call measures until settlement when all these conditions are true:

- The value is a real promise. A proxy of a promise and
  `Object.create(Promise.prototype)` are not.
- The prototype of the value is the `prototype` of the global `Promise` that the
  helpers read when the file starts. A subclass instance and a promise of a
  different realm have a different prototype.
- The value has no own property, with a string key or a symbol key.
- The `return` statement is not in the `try` block or the `catch` block of a
  `try` statement that has a `finally` block. A `return` in the `finally` block
  itself can measure until settlement.
- The `return` statement does not follow a `using` declaration in the same scope,
  or in a scope around it. The scope of a `for` loop includes its head.

If one of the checks or the `then` call of the helper throws, the call measures
only until the return.

The result of the call selects the end of `totalMs`:

| Result of the call | `totalMs` ends | Sample recorded |
|:-------------------|:---------------|:----------------|
| A promise that obeys the conditions, fulfilled or rejected | When the settlement callback runs | When the settlement callback runs |
| A promise that obeys the conditions and never settles | Not applicable | Never |
| Each other value, such as a custom thenable | When the function returns, after each `finally` block and each `using` resource | At the return |
| A synchronous throw | When the function throws | At the throw |

- `totalMs` starts at the start of the function body, after the default
  parameters. The creation time of a cached promise has no effect.
- `totalMs` includes the delay between settlement and the settlement callback.
- The `return` statement selects the measurement before an iterator closes. If
  that close throws, the sample still depends on the promise, not on the throw.
- `selfMs` is the synchronous time of the call, without nested sampled calls. The
  wait for settlement is not in the `selfMs` of the function or of its caller.
- The store does not show if a call fulfilled, rejected or threw.
- A read of the store does not include the calls that still wait for settlement.

A call that measures until settlement returns the promise that
`Promise.prototype.then` creates. It forwards the rejection reason, or it
resolves with the value of the original promise. These differences are visible to
the program:

- The two promises are different objects. A function that returns a cached
  promise gives a new object for each sampled call, so an identity comparison
  fails.
- The new promise settles after the original promise. The order of callbacks can
  change.
- The new promise reads the `then` property of the value again. If the value got a
  `then` method after the original promise fulfilled, the new promise follows it.
- The original promise counts as handled. The new promise needs its own rejection
  handler. If the program handles only the original promise and ignores the
  return value, the runtime reports an unhandled rejection that does not occur
  without sampling. By default, Node.js 15 and later then stop the process.

Unsampled calls and all other sampled calls return the original value. The
helpers do not call its `then` method or run its `get` trap. A sampled call does
read the prototype and can read the own keys. The `getPrototypeOf` and `ownKeys`
traps of a proxy can thus run.

In Node.js, an enabled `async_hooks` hook with an `init` callback adds own symbols
to each new promise. A call that returns such a promise measures only until the
return. In Node.js 23 and earlier, active `AsyncLocalStorage` has the same effect
by default.

## License

MIT
