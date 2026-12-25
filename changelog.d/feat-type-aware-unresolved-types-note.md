### Added

- **A strict type-aware run warns when an unresolved import can hide a use.** With `typeAware.require: "complete"`, a query with such a gap still passes the gate by default. The run now adds the note `type-aware-unresolved-types` to `gate_outcomes`, with the number of affected queries, and prints a warning. The exit code does not change. `fallow setup type-aware status` reports `require` and `unresolved_types`, and warns when the gate ignores these gaps. (Refs [#7364](https://github.com/fallow-rs/fallow/issues/7364))
