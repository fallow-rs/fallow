//! Minimal CLI entry point with a test key scoped to this executable.
use std::process::ExitCode;

fn main() -> std::io::Result<ExitCode> {
    let key = ed25519_dalek::SigningKey::from_bytes(&[7; 32]);
    fallow_engine::programmatic::extensions::install_test_extensions(
        std::env::current_exe()?,
        key.verifying_key().to_bytes(),
    );
    Ok(fallow_cli::run())
}
