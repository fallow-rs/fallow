### Added

- **`fallow mutation --plan --skipped` lists the equivalent mutants that Fallow leaves out.** The JSON adds `skipped` (`mutant_id`, `operator`, `reason`, `location`, `change`) and `counts.skipped_by_reason`. The MCP tool `mutation` with kind `plan` has the parameter `skipped`. (Closes [#6810](https://github.com/fallow-rs/fallow/issues/6810))

### Changed

- **`fallow mutation` no longer runs mutants that no test can kill.** Six syntactic rules find them, for example `x * 1` to `x / 1` and `while (1)` to `while (true)`. The default number of mutants decreases in a project with such code, so the score can increase. The other mutants keep their ids. After the upgrade, run `fallow mutation` again before `--recheck` if a saved report has such a survivor. (Closes [#6810](https://github.com/fallow-rs/fallow/issues/6810))
