### Fixed

- **Count error-level CSS findings in the `health-findings` gate.** `fallow health --css` now counts `styling_findings` whose `css-*` rule resolves to `error` in `gate_outcomes["health-findings"].observed`. Unless `--report-only`, `--min-score`, or `--min-severity` applies, any error-level CSS finding fails the run with exit code 1. Styling findings at `warn` remain advisory and exit 0. Thanks [@Smrtnyk](https://github.com/Smrtnyk) for the report. (Closes [#6606](https://github.com/fallow-rs/fallow/issues/6606))
