//! The options and the error of the entry points.

use std::{error::Error, fmt};

use oxc_coverage_instrument::InstrumentError;

use crate::wall_time::WallTimeOptions;

/// The extensions of one instrumentation run. The default selects none.
///
/// Start from [`ExtensionOptions::default`] and chain the `with_*` methods, one
/// for each field. The fields are public, so an assignment also works.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct ExtensionOptions {
    /// Opt-in per-function wall-time instrumentation. When set, eligible
    /// function bodies are wrapped to sample total wall time and self time
    /// into `globalThis.__fallow_wall_time__[path]`.
    ///
    /// A sampled call of a non-async function that returns a plain `Promise`
    /// can return a new promise. The [crate documentation](crate) gives the
    /// effects.
    ///
    /// Defaults to `None`, which emits no timing wrapper or helper.
    pub wall_time: Option<WallTimeOptions>,
    /// When true, attach an optional `x_fallow_functionMap` overlay to the
    /// resulting `FileCoverage`. The overlay carries a stable
    /// `fallow:fn:<hex>` identity per function, keyed by the same ids as
    /// `fnMap`, derived from the path, the name, and the start line of `decl`.
    /// Standard Istanbul consumers ignore the `x_`-prefixed field; downstream
    /// code-quality tools (Fallow et al.) use it to join AST inventories,
    /// runtime coverage, and source-mapped positions across runs without
    /// reconstructing identity from `(path, name, line, column)` after the
    /// fact.
    ///
    /// Defaults to `false`, which keeps the serialized map to the fields
    /// Istanbul consumers expect.
    pub function_identity_overlay: bool,
}

impl ExtensionOptions {
    /// Set [`ExtensionOptions::wall_time`].
    #[must_use]
    pub const fn with_wall_time(mut self, wall_time: Option<WallTimeOptions>) -> Self {
        self.wall_time = wall_time;
        self
    }

    /// Set [`ExtensionOptions::function_identity_overlay`].
    #[must_use]
    pub const fn with_function_identity_overlay(mut self, overlay: bool) -> Self {
        self.function_identity_overlay = overlay;
        self
    }
}

/// Error type for instrumentation with extensions.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum ExtensionError {
    /// The wall-time sample rate is not a finite number in `(0.0, 1.0]`, or its
    /// stride is above `i32::MAX`. The stride is `1 / rate`, rounded to the
    /// nearest integer.
    InvalidWallTimeSampleRate(f64),
    /// The instrumenter failed. The text of this error is the text of the
    /// inner one.
    Instrument(InstrumentError),
}

impl From<InstrumentError> for ExtensionError {
    fn from(error: InstrumentError) -> Self {
        Self::Instrument(error)
    }
}

impl fmt::Display for ExtensionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidWallTimeSampleRate(rate) => {
                write!(
                    f,
                    "invalid wall-time sample rate: {rate} must be a finite number in (0, 1] with stride at most {}",
                    i32::MAX
                )
            }
            Self::Instrument(error) => error.fmt(f),
        }
    }
}

impl Error for ExtensionError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::InvalidWallTimeSampleRate(_) => None,
            // The text already has the inner error, so the chain skips it.
            Self::Instrument(error) => error.source(),
        }
    }
}
