/// The exit codes 1 and 2 have one definition in the report contract. A
/// literal in the CLI or its host helpers can drift from that contract.
#[test]
fn cli_reads_contract_exit_codes_from_the_shared_constants() {
    use crate::architecture_boundaries::{read_source_without_line_comments, rust_sources_under};
    let needles = [
        concat!("ExitCode::from(", "1)"),
        concat!("ExitCode::from(", "2)"),
        concat!("process::exit(", "1)"),
        concat!("process::exit(", "2)"),
    ];
    // The stub copies the exit codes of the external sidecar, not the
    // report contract.
    let stub_sidecar = "crates/coverage-runner/src/bin/stub_sidecar.rs";
    let offenders: Vec<String> = rust_sources_under([
        "crates/cli/src",
        "crates/cli/tests",
        "crates/coverage-runner/src",
        "crates/coverage-runner/tests",
        "crates/output/src/host",
    ])
    .into_iter()
    .chain(["crates/output/src/exit_code.rs".to_owned()])
    .filter(|source_path| source_path != stub_sidecar)
    .filter(|source_path| {
        let source = read_source_without_line_comments(source_path)
            .unwrap_or_else(|error| panic!("read {source_path}: {error}"));
        needles.iter().any(|needle| source.contains(needle)) || has_literal_passthrough(&source)
    })
    .collect();
    assert!(
        offenders.is_empty(),
        "use exit_gate_failed(), exit_invalid_input(), an ErrorExitCode constant or the contract constants: {offenders:?}"
    );
}

/// `ErrorExitCode::passthrough` keeps a code from a lower layer. A
/// literal there skips the named constants.
fn has_literal_passthrough(source: &str) -> bool {
    let needle = concat!("passthrough", "(");
    source.match_indices(needle).any(|(index, _)| {
        source[index + needle.len()..]
            .trim_start()
            .starts_with(|c: char| c.is_ascii_digit())
    })
}

#[test]
fn the_passthrough_guard_rejects_a_literal_and_accepts_a_variable() {
    let literal = concat!("ErrorExitCode::passthrough", "(2)");
    let spaced = concat!("ErrorExitCode::passthrough", "(\n    3,\n)");
    let variable = concat!("ErrorExitCode::passthrough", "(error.exit_code)");
    assert!(has_literal_passthrough(literal));
    assert!(has_literal_passthrough(spaced));
    assert!(!has_literal_passthrough(variable));
}
