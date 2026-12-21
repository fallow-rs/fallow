### Fixed

- Reject unsupported explicit `--format` values before command execution on `watch`, `config cache`, `viz`, `license`, `telemetry`, `feedback`, `cloud`, `ci`, and `coverage` subcommands.
- Reject `--pretty` on `viz`, align `--diff-stdin` support with `--diff-file`, and reject analysis-only flags (`--group-by`, `--show-cascade`, `--fail-on-findings`) on `report`.
- Emit JSON error envelopes for argument parse errors on `schema`, while keeping `--help` output as plain text.
- Reject `--baseline` and `--save-baseline` on bare runs that exclude the dead-code graph pass, and reject blank `--workspace` selectors with exit code 2.
- Accept spaced negative numbers as values on `similar-code` numeric flags (`--threshold`, `--min-lines`, `--top`) and `--threads` so invalid values produce validation errors instead of unknown-flag errors.
