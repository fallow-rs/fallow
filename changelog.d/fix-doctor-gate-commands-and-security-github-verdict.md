### Fixed

- **`fallow doctor` checks only actual `fallow` commands in managed hooks.**
  A freshly installed `fallow-gate.sh` or managed Git pre-commit hook produces
  no false-positive command-path warnings from helper arguments, echo messages,
  or variable expansions. Obsolete v3 invocations in hooks still produce
  warnings.
- **`fallow security --format github-annotations` and `--format github-summary`
  emit gate verdicts.** Direct runs now use the shared replay printers so their
  output matches `fallow report --from` byte-for-byte while preserving live
  exit codes.
