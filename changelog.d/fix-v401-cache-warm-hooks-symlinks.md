### Fixed

- **A warm run repeats the warnings of a cold run.** A run that used the graph
  cache did not print the warnings about re-export cycles, re-export self-loops
  and a `tsconfig.json` that does not load. Each run now prints them.
  (Closes [#7052](https://github.com/fallow-rs/fallow/issues/7052),
  [#6993](https://github.com/fallow-rs/fallow/issues/6993))
- **The graph cache keeps `a\b.ts` and `a/b.ts` apart on macOS and Linux.** Both
  files had the same cache key, so a project with both files never used the
  cache. The first run after the update builds the graph cache again.
  (Closes [#6836](https://github.com/fallow-rs/fallow/issues/6836))
- **Security runs that overlap in one process use the correct cache entry.** Two
  runs in the MCP server or the Node API shared one record of the installed
  files that they read. Each run now has its own record.
  (Closes [#7037](https://github.com/fallow-rs/fallow/issues/7037))
- **The agent commit gate does not lose a repository when a child process
  fails.** The gate now finds the repositories of a `git commit` or `git push`
  command without child processes. Run `fallow setup hooks install --target agent`
  again to update an installed gate.
  (Closes [#6976](https://github.com/fallow-rs/fallow/issues/6976))
- **Fallow prints relative paths when the project root is behind a link.**
  `fallow config show --resolved` and the recovery command for a regression
  baseline printed absolute paths, for example in the macOS temp directory.
  (Closes [#6995](https://github.com/fallow-rs/fallow/issues/6995))
