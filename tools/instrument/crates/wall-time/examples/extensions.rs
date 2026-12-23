#![expect(clippy::print_stdout, reason = "example binary: println is the output")]
//! Runnable example: instrument a JS source string with both extensions.
//!
//! Run with: `cargo run -p fallow_coverage_extensions --example extensions`

use fallow_coverage_extensions::{ExtensionOptions, WallTimeOptions, instrument};
use oxc_coverage_instrument::InstrumentOptions;

fn main() {
    let extensions = ExtensionOptions::default()
        .with_wall_time(Some(WallTimeOptions::default()))
        .with_function_identity_overlay(true);
    let source = "const multiply = (x, y) => x * y;\nmultiply(3, 4);\n";
    let result = instrument(
        source,
        "example.js",
        &InstrumentOptions::default(),
        &extensions,
    )
    .unwrap();

    println!("{}", result.coverage_map_json());
    println!("{}", result.code);
}
