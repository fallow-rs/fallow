### Fixed

- **Git hooks now credit scripts invoked through a root path variable.**
  Hook scripts that compute the repository root in a shell variable, such as
  `node "$MONOREPO_ROOT/scripts/copy-wellknown.cjs"`, previously left those
  scripts reported as unused files. When a shell command argument starts with
  a variable followed by a path that exists under the repository root, Fallow
  now resolves it against the repository root.
  (Closes [#8043](https://github.com/fallow-rs/fallow/issues/8043))
