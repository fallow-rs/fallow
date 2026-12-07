### Added

- **`fallow audit --gate-test-files` and `--no-gate-test-files` set the test-file gate for one run.** The flags override `audit.gateTestFiles` in the config file, as `--fail-on-warnings` overrides `audit.failOnWarnings`. The MCP `audit` tool has a matching `gate_test_files` parameter. Thanks [@cr101](https://github.com/cr101) for the report. (Refs [#5955](https://github.com/fallow-rs/fallow/issues/5955))
