### Added

- `fallow mutation tasks` and `fallow mutation inspect` (CLI and MCP) now expose `authored.mode` (`"overlay"`) for whole-file overlay authored mutants and show `(whole file)` in text output.
- `fallow mutation --typecheck` now type-checks whole-file overlay authored edits and reports compile errors as `does_not_apply` with `reason: "type-error"`.
