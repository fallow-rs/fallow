### Fixed

- **Combined runs keep full dead-code metrics in health.** A dead-code baseline
  or a per-file rule override no longer lowers the `vital_signs` counts in a
  combined run, so they match standalone `fallow health`.
  (Closes [#7467](https://github.com/fallow-rs/fallow/issues/7467))
