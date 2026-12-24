### Fixed

- **`fallow dead-code` no longer prints `invalid entry pattern` for JSON text in a workflow `run` block.** A line such as `"server": {dockerfile: "apps/server/Dockerfile"},` gave an entry pattern with an unbalanced brace. Fallow now ignores such a word.
  (Closes [#7225](https://github.com/fallow-rs/fallow/issues/7225))
- **`fallow dead-code` now reads block and scalar scripts of GitLab CI.** A block item (`- |`) and a scalar value (`script: npm run build` or `script: |`) of `script`, `before_script` and `after_script` now credit their dependencies and files. Before, fallow reported those dependencies and files as unused.
- **`fallow dead-code` now joins the lines of a folded CI command.** In a `run: >-` block, consecutive lines are one command, so a script path on the second line is no longer an unused file. A command on the line after `run:` is also read.
