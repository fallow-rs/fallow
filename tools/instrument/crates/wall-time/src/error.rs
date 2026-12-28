//! The error of the entry points.

use std::{error::Error, fmt};

use oxc_coverage_instrument::InstrumentError;

/// Error type for instrumentation with wall-time sampling.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum WallTimeError {
    /// The sample rate is not a finite number in `(0.0, 1.0]`, or its stride is
    /// above `i32::MAX`. The stride is `1 / rate`, rounded to the nearest
    /// integer.
    InvalidSampleRate(f64),
    /// Wall-time sampling cannot be combined with
    /// [`CoverageMapStorage::External`](oxc_coverage_instrument::CoverageMapStorage::External),
    /// because wall-time readers need `fnMap` at runtime.
    ExternalCoverageMapStorage,
    /// The instrumenter failed. The text of this error is the text of the
    /// inner one.
    Instrument(InstrumentError),
}

impl From<InstrumentError> for WallTimeError {
    fn from(error: InstrumentError) -> Self {
        Self::Instrument(error)
    }
}

impl fmt::Display for WallTimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSampleRate(rate) => {
                write!(
                    f,
                    "invalid wall-time sample rate: {rate} must be a finite number in (0, 1] with stride at most {}",
                    i32::MAX
                )
            }
            Self::ExternalCoverageMapStorage => {
                write!(
                    f,
                    "wallTime cannot be combined with coverageMapStorage: 'external' because wall-time readers need fnMap at runtime"
                )
            }
            Self::Instrument(error) => error.fmt(f),
        }
    }
}

impl Error for WallTimeError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::InvalidSampleRate(_) | Self::ExternalCoverageMapStorage => None,
            // The text already has the inner error, so the chain skips it.
            Self::Instrument(error) => error.source(),
        }
    }
}
