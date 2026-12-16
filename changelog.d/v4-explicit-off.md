### Breaking

- **An explicit `off` also applies to selected rules.** A request for a
  disabled check produces a note in human output and in JSON
  `workspace_diagnostics`. Use `fallow migrate v4` to preserve selections
  that v3 could activate. Even with `--preserve-v3-defaults`, an unset
  `deprecated-export-in-use` now warns on unselected runs.
