### Fixed

- **The `parse-error` gate covers duplication.** A clone in a file that does not
  parse is not in the report, and the run passed even with
  `--fail-on-parse-error`. `fallow duplication` now accepts the flag and reads
  `failOnParseError`. `fallow audit` and the bare run now also count the files
  that their duplication analysis could not parse, also with
  `--only-analyses duplication`. A failed gate exits 1 and lists the files in
  `gate_outcomes["parse-error"]`. The gate stays off by default. A project that
  sets `failOnParseError: true` can get exit 1 from a duplication run that
  passed before.
  (Closes [#7876](https://github.com/fallow-rs/fallow/issues/7876))
