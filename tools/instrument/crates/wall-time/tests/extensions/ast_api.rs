//! The contract of `instrument_program` for a host that owns the program.

use fallow_coverage_extensions::{
    ExtensionError, ExtensionOptions, WallTimeOptions, instrument_program,
};
use oxc_allocator::Allocator;
use oxc_ast::ast::Program;
use oxc_codegen::Codegen;
use oxc_coverage_instrument::{InstrumentError, InstrumentOptions, InstrumentProgramResult};
use oxc_parser::Parser;
use oxc_semantic::{Scoping, SemanticBuilder};
use oxc_span::SourceType;

use crate::common::{eval_in_node_worker, instrument};
use crate::semantic_facts::semantic_facts;

fn both_extensions() -> ExtensionOptions {
    ExtensionOptions::default()
        .with_wall_time(Some(WallTimeOptions::new(1.0)))
        .with_function_identity_overlay(true)
}

fn instrument_as_host<'a>(
    allocator: &'a Allocator,
    source: &'a str,
    filename: &str,
    options: &InstrumentOptions,
    extensions: &ExtensionOptions,
) -> Result<(Program<'a>, InstrumentProgramResult), ExtensionError> {
    let mut parsed = Parser::new(allocator, source, SourceType::cjs()).parse();
    assert!(
        !parsed.diagnostics.has_errors(),
        "{filename}: the source parses"
    );
    let scoping = SemanticBuilder::new()
        .build(&parsed.program)
        .semantic
        .into_scoping();
    let result = instrument_program(
        allocator,
        &mut parsed.program,
        scoping,
        source,
        filename,
        options,
        extensions,
    )?;
    Ok((parsed.program, result))
}

fn print(program: &Program<'_>, scoping: Scoping, source: &str) -> String {
    Codegen::new()
        .with_source_text(source)
        .with_scoping(Some(scoping))
        .build(program)
        .code
}

/// The source gets each kind of wrapper: a synchronous and an async function, a
/// concise arrow and a method.
#[test]
fn the_returned_scoping_is_that_of_a_new_semantic_pass() {
    let source = "function answer() { return 42; }
async function later(x) { try { return await x; } finally { await 0; } }
const twice = (x) => x * 2;
class Box { get value() { return twice(answer()); } }
later(new Box().value);";
    let filename = "host-wall-time.js";
    let allocator = Allocator::default();
    let (program, result) = instrument_as_host(
        &allocator,
        source,
        filename,
        &InstrumentOptions::default(),
        &both_extensions(),
    )
    .expect("instrument parsed program");

    let maintained = semantic_facts(&program, &result.scoping);
    let code = print(&program, result.scoping, source);
    let rebuilt = SemanticBuilder::new()
        .build(&program)
        .semantic
        .into_scoping();
    assert_eq!(maintained, semantic_facts(&program, &rebuilt));

    let run = eval_in_node_worker(&format!(
        "{code}\nconsole.log(globalThis.__fallow_wall_time__[{filename:?}].f[0].samples);"
    ));
    assert!(run.ok, "{}\n{code}", run.stderr);
    assert_eq!(run.stdout.trim(), "1");
}

#[test]
fn both_entry_points_give_the_same_program_and_map() {
    let source = "const twice = (x) => x * 2;\nasync function run() { return twice(await 2); }";
    let allocator = Allocator::default();
    let extensions = both_extensions();
    let (program, result) = instrument_as_host(
        &allocator,
        source,
        "both.js",
        &InstrumentOptions::default(),
        &extensions,
    )
    .expect("instrument parsed program");
    let from_source = instrument(source, "both.js", &extensions).expect("instrument source");

    assert!(result.coverage_map.x_fallow_function_map.is_some());
    assert_eq!(result.coverage_map_json(), from_source.coverage_map_json());
    assert_eq!(print(&program, result.scoping, source), from_source.code);
}

#[test]
fn errors_are_those_of_the_options_or_of_the_instrumenter() {
    let allocator = Allocator::default();
    let bad_rate = ExtensionOptions::default().with_wall_time(Some(WallTimeOptions::new(2.0)));
    let error = instrument_as_host(
        &allocator,
        "",
        "a.js",
        &InstrumentOptions::default(),
        &bad_rate,
    )
    .expect_err("the rate is out of range");
    assert_eq!(
        error.to_string(),
        "invalid wall-time sample rate: 2 must be a finite number in (0, 1] with stride at most 2147483647"
    );

    let bad_variable = InstrumentOptions::default().with_coverage_variable("not valid".to_string());
    let error = instrument_as_host(
        &allocator,
        "",
        "a.js",
        &bad_variable,
        &ExtensionOptions::default(),
    )
    .expect_err("the coverage variable is not an identifier");
    let ExtensionError::Instrument(inner) = &error else {
        panic!("unexpected error: {error}")
    };
    assert!(matches!(inner, InstrumentError::InvalidCoverageVariable(_)));
    assert_eq!(error.to_string(), inner.to_string());
}
