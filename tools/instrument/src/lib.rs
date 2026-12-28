//! Node.js bindings of `@fallow-cli/instrument`: `instrument` and
//! `applyCounters` from `oxc-coverage-instrument`, with the `wallTime` option.

#![expect(
    clippy::needless_pass_by_value,
    reason = "napi-derive requires owned types in JS-facing signatures"
)]
#![cfg_attr(
    test,
    expect(
        clippy::expect_used,
        reason = "tests use expect to keep fixture setup concise"
    )
)]

mod options;

use std::fmt;

use napi_derive::napi;

use crate::options::core_instrument_options_from;
pub use crate::options::{
    CompatProfile, CounterSet, CoverageMapStorage, FileWallTime, FunctionWallTime,
    InstrumentOptions, InstrumentSourceType, WallTimeOptions,
};

/// A coverage pragma comment that was found but not handled.
#[napi(object)]
pub struct UnhandledPragma {
    /// The full comment text.
    pub comment: String,
    /// 1-based line number.
    pub line: u32,
    /// 0-based column.
    pub column: u32,
}

/// Result of instrumenting a source file.
#[napi(object)]
pub struct InstrumentResult {
    /// The instrumented source code with coverage counters injected.
    pub code: String,
    /// Istanbul-compatible coverage map as a JSON string.
    /// Parse with `JSON.parse()` to get the coverage object.
    pub coverage_map: String,
    /// The hash that the instrumented code stores as `hash` on the runtime
    /// coverage object of the file. Compare the two to find stale counters.
    pub coverage_hash: String,
    /// Output source map JSON string. Present only when the `sourceMap` option
    /// is `true`.
    pub source_map: Option<String>,
    /// Unhandled pragma comments found during instrumentation.
    pub unhandled_pragmas: Vec<UnhandledPragma>,
}

/// The source file of one call, with the strings that Node-API copies out of JavaScript.
struct Source {
    text: String,
    filename: String,
}

impl Source {
    fn instrument(
        &self,
        options: Option<InstrumentOptions>,
    ) -> napi::Result<oxc_coverage_instrument::InstrumentResult> {
        let (core, wall_time) = core_instrument_options_from(options)?;
        fallow_wall_time::instrument(&self.text, &self.filename, &core, wall_time)
            .map_err(generic_failure)
    }
}

/// Instrument a JavaScript or TypeScript source file for coverage collection.
///
/// Parses `source` with Oxc, injects Istanbul-compatible coverage counters via
/// AST mutation, and returns the instrumented code with a coverage map.
///
/// # Errors
///
/// Returns an error if:
///   * `options` has an unknown field or a field of a wrong type
///   * `emitDecoratorMetadata` is `true` while `experimentalDecorators` is not
///   * `coverageVariable` is not a safe standalone JavaScript identifier
///   * `counters` is `'functions'` and `reportLogic` or
///     `trackOptionalChainBranches` is `true`
///   * `wallTime` is enabled and `coverageMapStorage` is `'external'`
///   * `wallTime.sampleRate` is not finite, outside `(0, 1]`, or has stride above `2147483647`
///   * `source` fails to parse
///   * the TypeScript-strip pass reports a diagnostic
#[napi(
    ts_args_type = "source: string, filename: string, options?: InstrumentOptions | undefined | null"
)]
pub fn instrument(
    source: String,
    filename: String,
    options: Option<serde_json::Value>,
) -> napi::Result<InstrumentResult> {
    let options = options
        .map(serde_json::from_value::<InstrumentOptions>)
        .transpose()
        .map_err(|error| {
            napi::Error::new(
                napi::Status::InvalidArg,
                format!("invalid instrument options: {error}"),
            )
        })?;
    let mut result = Source {
        text: source,
        filename,
    }
    .instrument(options)?;

    let unhandled_pragmas = std::mem::take(&mut result.unhandled_pragmas)
        .into_iter()
        .map(|p| UnhandledPragma {
            comment: p.comment,
            line: p.line,
            column: p.column,
        })
        .collect();

    Ok(InstrumentResult {
        code: std::mem::take(&mut result.code),
        coverage_hash: std::mem::take(&mut result.coverage_hash),
        source_map: result.source_map.take(),
        unhandled_pragmas,
        coverage_map: result.into_coverage_map_json(),
    })
}

/// Set the counts of a runtime coverage object on the coverage map of the same
/// `instrument` call.
///
/// `coverage_map` and `coverage_hash` are `coverageMap` and `coverageHash` of
/// the result. `counters` is the JSON text of the object that the code of
/// `coverageMapStorage: 'external'` keeps in `__coverage__[path]`. The return
/// value is the JSON text of one Istanbul `FileCoverage`.
///
/// The counts replace those of `coverage_map`. For two runtime objects of one
/// file, call this function for each object, then merge the resulting maps.
///
/// A count above `4294967295` becomes `4294967295`.
///
/// # Errors
///
/// Returns an error if:
///   * `coverage_map` is not an Istanbul `FileCoverage`
///   * `counters` is not a runtime object of the external mode
///   * the `hash` or the `path` of `counters` belongs to another map
///   * the number of counters or of branch arms differs from the map
#[napi]
pub fn apply_counters(
    coverage_map: String,
    coverage_hash: String,
    counters: String,
) -> napi::Result<String> {
    let mut map = oxc_coverage_instrument::FileCoverage::from_json(&coverage_map)
        .map_err(|error| invalid_argument("coverage map", error))?;
    let counters: oxc_coverage_instrument::ExternalCounters =
        serde_json::from_str(&counters).map_err(|error| invalid_argument("counters", error))?;
    oxc_coverage_instrument::apply_external_counters(&mut map, &coverage_hash, &counters)
        .map_err(|error| invalid_argument("counters", error))?;
    serde_json::to_string(&map).map_err(generic_failure)
}

/// The version of `oxc_coverage_instrument` that this package contains.
///
/// Two instrumenters give a function the same name and the same `fnMap` id only
/// when they contain the same version. Compare this value with the version of
/// the `oxc-coverage-instrument` package when a program uses both.
#[napi]
pub fn core_version() -> &'static str {
    env!("CORE_VERSION")
}

fn generic_failure<E: fmt::Display>(err: E) -> napi::Error {
    napi::Error::new(napi::Status::GenericFailure, err.to_string())
}

fn invalid_argument<E: fmt::Display>(kind: &str, err: E) -> napi::Error {
    napi::Error::new(napi::Status::InvalidArg, format!("invalid {kind}: {err}"))
}
