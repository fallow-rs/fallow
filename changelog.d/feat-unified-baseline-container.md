### Changed

- **Use one v4 baseline file for dead code, architecture, duplication and health.** Each analysis checks its saved settings before it hides findings. Health compares function identities. Dead code and architecture keep the `dc1` keys. Run `fallow migrate v4 --write` for old baseline files, `audit.*Baseline` keys and embedded `regression.baseline` counts.
  (Refs [#6402](https://github.com/fallow-rs/fallow/issues/6402))
