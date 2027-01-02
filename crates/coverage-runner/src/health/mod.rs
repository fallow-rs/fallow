pub mod coverage;
#[cfg(test)]
mod coverage_caller_tests;
mod coverage_format;
mod coverage_inputs;
mod coverage_license;
mod coverage_remap;
mod coverage_rows;
mod coverage_sidecar;
pub mod optimization_target;

pub const MIN_COGNITIVE_COST: u16 = 1;

#[cfg(any(feature = "commands", test))]
mod session;
#[cfg(any(feature = "commands", test))]
pub use session::*;
