### Fixed

- **`fallow dead-code` no longer reads words inside `${VAR:?...}` parameter expansions as entry patterns.** Shell word and command splitting now keep balanced `${...}` expressions in a single token instead of breaking on whitespace or shell operators inside an operand such as `:?`, `:-`, `:=`, or `:+`. Before, workflow-run shell scripts with messages like `repo=${REPO:?must be a/b}` split the message into separate tokens, printing invalid entry pattern warnings or seeding files named in the message as entry points.
  (Closes [#5743](https://github.com/fallow-rs/fallow/issues/5743))
