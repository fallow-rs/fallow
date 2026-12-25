//! Node.js bindings of `@fallow-cli/instrument`: the `instrument` function of
//! `oxc-coverage-instrument` with one more option, `wallTime`.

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
    CompatProfile, FileWallTime, FunctionWallTime, InstrumentOptions, InstrumentSourceType,
    WallTimeOptions,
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
        source_map: result.source_map.take(),
        unhandled_pragmas,
        coverage_map: result.into_coverage_map_json(),
    })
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
