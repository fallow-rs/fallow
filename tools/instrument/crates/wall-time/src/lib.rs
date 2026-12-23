//! The Fallow extensions of [`oxc_coverage_instrument`]: per-function wall-time
//! sampling and the `x_fallow_functionMap` identity overlay.
//!
//! [`instrument`] and [`instrument_program`] are the entry points of
//! `oxc_coverage_instrument` with the extensions that [`ExtensionOptions`]
//! selects. The crate uses the public extension API of that crate,
//! [`InstrumentExtension`](oxc_coverage_instrument::InstrumentExtension), and
//! no other access to it.
//!
//! ```
//! use fallow_coverage_extensions::{ExtensionOptions, WallTimeOptions, instrument};
//! use oxc_coverage_instrument::InstrumentOptions;
//!
//! let extensions = ExtensionOptions::default()
//!     .with_wall_time(Some(WallTimeOptions::default()))
//!     .with_function_identity_overlay(true);
//! let source = "function add(a, b) { return a + b; }";
//! let result = instrument(source, "add.js", &InstrumentOptions::default(), &extensions)?;
//!
//! let overlay = result.coverage_map.x_fallow_function_map.expect("the overlay is on");
//! assert!(overlay["0"].id.starts_with("fallow:fn:"));
//! assert!(result.code.contains("__fallow_wall_time__"));
//! # Ok::<(), fallow_coverage_extensions::ExtensionError>(())
//! ```
//!
//! ## Wall-time sampling
//!
//! Each wrapped function checks an inline `Int32Array` countdown. Unsampled
//! calls do not read a clock or allocate an object. Sampled calls update
//! `globalThis.__fallow_wall_time__[path]` with monotonic totals. The keys are
//! the `fnMap` ids of the coverage object, which is in the global variable that
//! [`InstrumentOptions::coverage_variable`] selects:
//! `{ path, hash, sampleRate, sampleEvery, f: { [id]: { samples, totalMs, selfMs, maxTotalMs, histogram } } }`.
//!
//! - **Total time (`totalMs`)**: measures elapsed wall time from entry to
//!   return or throw. For `async` functions and non-async functions that
//!   return a plain `Promise`, measurement can continue until settlement. The
//!   section below gives the limits for non-async functions.
//! - **Self time (`selfMs`)**: measures active synchronous time. It excludes
//!   nested sampled calls (including cross-file calls) and awaited idle time.
//!   An `async` function with `for await` or `await using` records `totalMs`
//!   and `0` `selfMs` to keep the sync stack balanced.
//! - **Histogram (`histogram`)**: counts sampled calls by total time in 16
//!   log2 buckets. Bucket `0` counts calls below 0.25 ms, bucket `k` counts
//!   calls in `[2^(k-3), 2^(k-2))` ms, and bucket `15` counts calls of
//!   4096 ms or more.
//! - **Skipped functions**: the extension skips generators (`function*`,
//!   `async function*`) and pragma-ignored functions. It also skips bodies
//!   whose top-level function declarations collide with a parameter, a `var`,
//!   another top-level function declaration, or a function declaration in a
//!   nested block. It also skips a body that has a top-level function
//!   declaration and a direct `eval` call.
//!
//! ### Non-async functions that return a `Promise`
//!
//! A sampled call measures until settlement only for a real promise that has
//! the prototype of the global `Promise` and no own property. The `return` must
//! not be in the `try` or `catch` block of a statement that has a `finally`
//! block. A `return` in the `finally` block itself has no such limit. Each other
//! value ends the measurement at the return. Examples are a custom thenable, a
//! subclass instance, a proxy, and `Object.create(Promise.prototype)`.
//!
//! - The helpers record the sample when the settlement callback runs, for a
//!   fulfilled and for a rejected promise. If a measured promise never settles,
//!   the call gives no sample. A synchronous throw records its sample at the
//!   throw.
//! - `selfMs` contains only the synchronous time of the call.
//! - The call returns a new promise that resolves with the same value or
//!   forwards the rejection reason. It is a different object and settles after
//!   the original.
//! - The original promise counts as handled, and the new promise needs its own
//!   rejection handler. If the program ignores the return value, a rejection
//!   that it handles on the original promise becomes an unhandled rejection.
//!
//! The README of this crate has the full list of conditions and limits.

mod extensions;
mod function_identity;
mod options;
mod wall_time;

use oxc_allocator::Allocator;
use oxc_ast::ast::Program;
use oxc_coverage_instrument::{
    InstrumentOptions, InstrumentProgramResult, InstrumentResult, instrument_program_with,
    instrument_with,
};
use oxc_semantic::Scoping;

use crate::extensions::Extensions;
pub use crate::options::{ExtensionError, ExtensionOptions};
pub use crate::wall_time::{WALL_TIME_VARIABLE, WallTimeOptions};

/// Instrument a source file as [`oxc_coverage_instrument::instrument`] does,
/// with the extensions that `extensions` selects.
///
/// With the default [`ExtensionOptions`], the result is that of
/// [`oxc_coverage_instrument::instrument`].
///
/// # Errors
///
/// - [`ExtensionError::InvalidWallTimeSampleRate`] if
///   [`ExtensionOptions::wall_time`] has a non-finite rate, a rate outside
///   `(0.0, 1.0]`, or a rounded stride larger than `i32::MAX`
/// - [`ExtensionError::Instrument`] for each error of the instrumenter
pub fn instrument(
    source: &str,
    filename: &str,
    options: &InstrumentOptions,
    extensions: &ExtensionOptions,
) -> Result<InstrumentResult, ExtensionError> {
    let extensions = Extensions::new(extensions)?;
    let allocator = Allocator::default();
    Ok(instrument_with(
        &allocator, source, filename, options, extensions,
    )?)
}

/// Instrument a host-owned program as
/// [`oxc_coverage_instrument::instrument_program`] does, with the extensions
/// that `extensions` selects.
///
/// The wall-time wrappers and helpers have no semantic data. With
/// [`ExtensionOptions::wall_time`], the returned scoping is thus the result of a
/// new semantic pass. Discard each scope, symbol and reference id of the earlier
/// scoping, also when a value is equal to a new id. For a file with an
/// ignore-file hint, the function returns `scoping` and does not change the
/// program.
///
/// # Errors
///
/// - [`ExtensionError::InvalidWallTimeSampleRate`] when
///   [`ExtensionOptions::wall_time`] has an invalid sample rate
/// - [`ExtensionError::Instrument`] for each error of the instrumenter
pub fn instrument_program<'a>(
    allocator: &'a Allocator,
    program: &mut Program<'a>,
    scoping: Scoping,
    source_text: &str,
    filename: &str,
    options: &InstrumentOptions,
    extensions: &ExtensionOptions,
) -> Result<InstrumentProgramResult, ExtensionError> {
    let extensions = Extensions::new(extensions)?;
    Ok(instrument_program_with(
        allocator,
        program,
        scoping,
        source_text,
        filename,
        options,
        extensions,
    )?)
}
