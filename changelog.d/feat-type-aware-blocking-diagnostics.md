### Added

- **Type-aware output shows the blocking diagnostics for each unavailable project.** Blocked entries in `_meta.type_aware.projects[]` and `_meta.check.type_aware.projects[]` now include an optional `blocking_diagnostics` sample of up to 5 entries. Each entry reports `kind`, optional `file` and `line`, `code`, and `message`, with project-local errors first. Human output prints these diagnostics below the action line. (Closes [#6368](https://github.com/fallow-rs/fallow/issues/6368))
