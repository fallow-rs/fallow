### Added

- **`typeAware.unresolvedTypes` makes the type-aware gate strict about unresolved imports.** With `"incomplete"`, each query that an unresolved import can affect gets the status `partial` and the reason `unresolved-types`. Together with `typeAware.require: "complete"`, the run then fails. The default is `"warn"`, which keeps the status and records the gap in `input_gaps`. (Refs [#7364](https://github.com/fallow-rs/fallow/issues/7364))
