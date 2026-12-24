### Fixed

- **MCP tools accept an empty text for an optional scope again.** Some clients fill each unused parameter with `""`. In 4.0.0, `analyze`, `security` and `project` then failed with "git ref cannot be empty". Each tool now reads an empty or blank `root`, `config`, `workspace`, `changed_since`, `changed_workspaces`, `base` and `package` as not set. In Code Mode, a call with an empty `root` now uses the `root` of `code_execute`. (Closes [#7537](https://github.com/fallow-rs/fallow/issues/7537))
