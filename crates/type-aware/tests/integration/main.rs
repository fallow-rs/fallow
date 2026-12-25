//! Tests for the TypeScript companion and the mutation runner.

mod common;
mod config_load_errors;
mod config_type_aware;
#[cfg(feature = "mutation")]
mod mutation_explicit_diff;
#[cfg(unix)]
mod pnpm_store;
mod run_error_codes;
mod scope_parity;
