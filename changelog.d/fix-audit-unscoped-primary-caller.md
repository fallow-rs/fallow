### Fixed

- **`fallow audit` prefers a changed caller for unlisted findings in unscoped runs.**
  Unlisted dependency and binary findings now order a changed caller first in
  the shared audit engine so CLI, MCP, and programmatic outputs stay consistent
  while keeping the full list of callers.
  (Closes [#8157](https://github.com/fallow-rs/fallow/issues/8157))
