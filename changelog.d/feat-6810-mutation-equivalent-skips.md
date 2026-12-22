### Added

- **`fallow mutation --plan --skipped` lists the equivalent mutants that Fallow leaves out.** The JSON adds `skipped` (`mutant_id`, `operator`, `reason`, `location`, `change`) and `counts.skipped_by_reason`. The MCP tool `mutation` with kind `plan` has the parameter `skipped`. (Closes [#6810](https://github.com/fallow-rs/fallow/issues/6810))

### Changed

- **`fallow mutation` no longer runs mutants that a syntactic rule proves equivalent.** Examples are `x * 1` to `x / 1` and `while (1)` to `while (true)`. The rules also leave out an edit that repeats the flip of a kept `negate-condition` mutant. The default number of mutants decreases in a project with such code, and the score can increase. The other mutants keep their ids, and `inspect` and `--recheck` still accept a mutant of a saved report that a new plan leaves out. (Closes [#6810](https://github.com/fallow-rs/fallow/issues/6810))

### Fixed

- **`fallow mutation test-run` rejects `--plan`.** Before, the command ignored the flag and ran the tests, although a plan runs no code. It now exits with code 2. (Closes [#6810](https://github.com/fallow-rs/fallow/issues/6810))
