### Added

- **`audit.gateTestFiles` lets `fallow audit` gate complexity findings in test files.** By default, a complexity finding in a test file has `effective_severity: warn` and `gate_exemption: "test-file"`, and it never fails the audit. Set `audit.gateTestFiles: true` to remove this exemption. A test-file finding then keeps its rule severity, has no `gate_exemption`, and the active gate counts it. The default does not change. Thanks [@cr101](https://github.com/cr101) for the report. (Closes [#5955](https://github.com/fallow-rs/fallow/issues/5955))
