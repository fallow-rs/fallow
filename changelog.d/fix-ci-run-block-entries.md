### Fixed

- **`fallow dead-code` no longer prints `invalid entry pattern` for JSON text in a workflow `run` block.** A line such as `"server": {dockerfile: "apps/server/Dockerfile"},` gave an entry pattern with an unbalanced brace. Fallow now ignores such a word.
  (Closes [#7225](https://github.com/fallow-rs/fallow/issues/7225))
- **`fallow dead-code` now reads all GitLab CI script forms.** A block item (`- |`) and a scalar value (`script: npm run build` or `script: |`) in `script`, `before_script` and `after_script` now credit their dependencies and files. Before, fallow reported those dependencies and files as unused.
