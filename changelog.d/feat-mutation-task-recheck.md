### Added

- **`fallow mutation tasks` gives the covering test counts and a recheck command for each task.** `covering_tests` lists each covering test file with its number of tests, with the highest count first. `recheck` is the shell command that runs only that mutant again. It includes the `--report`, `--config` and authored `--mutants` paths of the `tasks` call. A stale task has no `recheck`, and neither has a task with an input path that the shell can change. The human and Markdown output show the command and the first three files. The MCP tool `mutation` with kind `tasks` returns the same fields.
  (Closes [#6812](https://github.com/fallow-rs/fallow/issues/6812))
