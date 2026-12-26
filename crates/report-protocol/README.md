# fallow-report-protocol

This crate holds the report contract that the fallow command-line tools share.
A tool that emits a fallow report uses these types, so all reports have the
same shape.

The crate contains:

- `ReportHeader`: the common header fields (`protocol_version`,
  `schema_version`, `kind`, `version`, and `elapsed_ms`) of standard analysis
  JSON reports.
- `Finding`, `Location`, `Action`, `TextEdit`, `Severity`, `AnalysisKind`, and
  `Language`: Phase 0 target shape for language-neutral findings and
  remediations. No existing v1 analyzer report emits `Finding` yet, and
  `Finding` does not parse legacy v1 `findings[]` rows directly.
- `IdScheme`, `fnv1a64_parts`, `fnv1a64_parts_hex`, and `fnv1a64_hex`: stable
  FNV-1a 64 fingerprints and versioned finding identifier formatting.
- `ErrorOutput` and `InfoOutput`: the JSON error and info documents that a
  command writes to stdout when `--format json` is active.
- `GateOutcome`, `GateStatus`, `GateAdjustment`, `GateAdjustmentReason`,
  `GateFile` and `GateFileReason`: the verdict of one gate on one run.
- `GateOutcomes<K>`: the verdict of every gate of one run, keyed by gate name.
  Each tool supplies its own key type. `fallow-output` uses
  `GateOutcomes<GateName>`.
- `exit_code`: the process exit codes of the contract. `fallow-cli` reads
  `EXIT_OK`, `EXIT_GATE_FAILED` and `EXIT_INVALID_INPUT` from this module.
- `REPORT_PROTOCOL_VERSION`: the version of the wire contract.

The crate version follows the fallow release. The wire version is
`REPORT_PROTOCOL_VERSION`, not the crate version.

Enable the `schema` feature to derive `schemars::JsonSchema` for each type.

The crate depends on no other fallow crate and on no JavaScript type.

## License

MIT
