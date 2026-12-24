//! Sets up the N-API link flags and passes the locked version of
//! `oxc_coverage_instrument` to the crate as `CORE_VERSION`.

use std::error::Error;
use std::fs;

const CORE_CRATE: &str = "oxc_coverage_instrument";

fn main() -> Result<(), Box<dyn Error>> {
    napi_build::setup();
    println!("cargo::rerun-if-changed=Cargo.lock");
    let lock = fs::read_to_string("Cargo.lock")?.replace("\r\n", "\n");
    let version = lock
        .split_once(&format!("name = \"{CORE_CRATE}\"\nversion = \""))
        .and_then(|(_, rest)| rest.split_once('"'))
        .map(|(version, _)| version)
        .ok_or_else(|| format!("Cargo.lock has no version of {CORE_CRATE}"))?;
    println!("cargo::rustc-env=CORE_VERSION={version}");
    Ok(())
}
