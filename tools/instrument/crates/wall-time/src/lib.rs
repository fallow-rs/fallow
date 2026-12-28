//! Per-function wall-time sampling for [`oxc_coverage_instrument`].
//!
//! [`instrument`] and [`instrument_program`] are the entry points of
//! `oxc_coverage_instrument` with one more argument, the options of the
//! sampling. The crate uses the public extension API of that crate,
//! [`InstrumentExtension`](oxc_coverage_instrument::InstrumentExtension), and
//! no other access to it.
//!
//! ```
//! use fallow_wall_time::{WallTimeOptions, instrument};
//! use oxc_coverage_instrument::InstrumentOptions;
//!
//! let source = "function add(a, b) { return a + b; }";
//! let wall_time = Some(WallTimeOptions::default());
//! let result = instrument(source, "add.js", &InstrumentOptions::default(), wall_time)?;
//!
//! assert!(result.code.contains("__fallow_wall_time__"));
//! # Ok::<(), fallow_wall_time::WallTimeError>(())
//! ```
//!
//! ## Data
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
//! ## Non-async functions that return a `Promise`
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
//! The README of the npm package has the full list of conditions and limits.

mod error;
mod wall_time;

use oxc_allocator::Allocator;
use oxc_ast::ast::Program;
use oxc_coverage_instrument::{
    CoverageMapStorage, InstrumentOptions, InstrumentProgramResult, InstrumentResult,
    instrument_program_with, instrument_with,
};
use oxc_semantic::Scoping;

pub use crate::error::WallTimeError;
use crate::wall_time::WallTimePass;
pub use crate::wall_time::{WALL_TIME_VARIABLE, WallTimeOptions};

/// Instrument a source file as [`oxc_coverage_instrument::instrument`] does,
/// and add wall-time sampling when `wall_time` is set.
///
/// Without `wall_time`, the result is that of
/// [`oxc_coverage_instrument::instrument`].
///
/// # Errors
///
/// - [`WallTimeError::InvalidSampleRate`] if `wall_time` has a non-finite rate,
///   a rate outside `(0.0, 1.0]`, or a rounded stride larger than `i32::MAX`
/// - [`WallTimeError::ExternalCoverageMapStorage`] if `wall_time` is set and
///   `options.coverage_map_storage` is [`CoverageMapStorage::External`]
/// - [`WallTimeError::Instrument`] for each error of the instrumenter
pub fn instrument(
    source: &str,
    filename: &str,
    options: &InstrumentOptions,
    wall_time: Option<WallTimeOptions>,
) -> Result<InstrumentResult, WallTimeError> {
    let Some(wall_time) = wall_time else {
        return Ok(oxc_coverage_instrument::instrument(
            source, filename, options,
        )?);
    };
    let pass = WallTimePass::new(wall_time)?;
    if options.coverage_map_storage == CoverageMapStorage::External {
        return Err(WallTimeError::ExternalCoverageMapStorage);
    }
    let allocator = Allocator::default();
    Ok(instrument_with(
        &allocator, source, filename, options, pass,
    )?)
}

/// The source of a host-owned program.
#[derive(Debug, Clone, Copy)]
pub struct SourceFile<'s> {
    /// The text that the program was parsed from.
    pub text: &'s str,
    /// The path that the coverage map and the wall-time store use as their key.
    pub filename: &'s str,
}

/// Instrument a host-owned program as
/// [`oxc_coverage_instrument::instrument_program`] does, with wall-time
/// sampling.
///
/// The wall-time wrappers and helpers have no semantic data. The returned
/// scoping is thus the result of a new semantic pass. Discard each scope,
/// symbol and reference id of the earlier scoping, also when a value is equal
/// to a new id. For a file with an ignore-file hint, the function returns
/// `scoping` and does not change the program.
///
/// # Errors
///
/// - [`WallTimeError::InvalidSampleRate`] when `wall_time` has an invalid
///   sample rate
/// - [`WallTimeError::ExternalCoverageMapStorage`] when
///   `options.coverage_map_storage` is [`CoverageMapStorage::External`]
/// - [`WallTimeError::Instrument`] for each error of the instrumenter
pub fn instrument_program<'a>(
    allocator: &'a Allocator,
    program: &mut Program<'a>,
    scoping: Scoping,
    source: SourceFile<'_>,
    options: &InstrumentOptions,
    wall_time: WallTimeOptions,
) -> Result<InstrumentProgramResult, WallTimeError> {
    let pass = WallTimePass::new(wall_time)?;
    if options.coverage_map_storage == CoverageMapStorage::External {
        return Err(WallTimeError::ExternalCoverageMapStorage);
    }
    Ok(instrument_program_with(
        allocator,
        program,
        scoping,
        source.text,
        source.filename,
        options,
        pass,
    )?)
}

#[cfg(test)]
#[expect(
    clippy::expect_used,
    reason = "tests use expect to keep fixture setup concise"
)]
mod tests {
    use oxc_allocator::Allocator;
    use oxc_coverage_instrument::{CounterSet, CoverageMapStorage, InstrumentOptions};
    use oxc_parser::Parser;
    use oxc_semantic::SemanticBuilder;
    use oxc_span::SourceType;

    use super::{SourceFile, WallTimeError, WallTimeOptions, instrument, instrument_program};

    #[test]
    fn instrument_rejects_wall_time_with_external_storage() {
        let options =
            InstrumentOptions::default().with_coverage_map_storage(CoverageMapStorage::External);
        let err = instrument(
            "function f() { return 1; }",
            "a.js",
            &options,
            Some(WallTimeOptions::default()),
        )
        .expect_err("wallTime requires inline coverageMapStorage");
        assert!(matches!(err, WallTimeError::ExternalCoverageMapStorage));
        assert!(err.to_string().contains("coverageMapStorage: 'external'"));
    }

    #[test]
    fn instrument_allows_external_storage_without_wall_time() {
        let options =
            InstrumentOptions::default().with_coverage_map_storage(CoverageMapStorage::External);
        let result = instrument("function f() { return 1; }", "a.js", &options, None)
            .expect("external storage works without wallTime");
        assert!(!result.coverage_hash.is_empty());
        assert!(!result.code.contains("__fallow_wall_time__"));
    }

    #[test]
    fn instrument_program_rejects_external_storage() {
        let source = "function f() { return 1; }";
        let allocator = Allocator::default();
        let mut parsed = Parser::new(&allocator, source, SourceType::mjs()).parse();
        assert!(parsed.diagnostics.is_empty());
        let scoping = SemanticBuilder::new()
            .build(&parsed.program)
            .semantic
            .into_scoping();
        let options =
            InstrumentOptions::default().with_coverage_map_storage(CoverageMapStorage::External);
        let err = instrument_program(
            &allocator,
            &mut parsed.program,
            scoping,
            SourceFile {
                text: source,
                filename: "a.js",
            },
            &options,
            WallTimeOptions::default(),
        )
        .expect_err("instrument_program rejects external storage");
        assert!(matches!(err, WallTimeError::ExternalCoverageMapStorage));
    }

    #[test]
    fn instrument_allows_wall_time_with_function_counters_and_inline_storage() {
        let options = InstrumentOptions::default()
            .with_counters(CounterSet::Functions)
            .with_coverage_map_storage(CoverageMapStorage::Inline);
        let result = instrument(
            "function f(x) { return x ? 1 : 2; }",
            "a.js",
            &options,
            Some(WallTimeOptions::new(1.0)),
        )
        .expect("wallTime works with function counters and inline storage");
        assert!(result.code.contains("__fallow_wall_time__"));
        assert!(result.coverage_map.statement_map.is_empty());
        assert!(result.coverage_map.branch_map.is_empty());
        assert_eq!(result.coverage_map.fn_map.len(), 1);
    }
}
