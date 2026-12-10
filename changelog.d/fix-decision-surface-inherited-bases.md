### Fixed

- **The decision surface of the API and the MCP server no longer shows default-branch work as a decision of the change.** A branch can track its own upstream and merge the default branch. On such a branch, `run_decision_surface` now compares against each inherited base, as `fallow audit` does. A boundary edge, a cycle or a public export that the default branch added is not new. A public export that the default branch removed is not a removal of the change. A renamed file in an old cycle also no longer shows as a new cycle.
  (Closes [#6080](https://github.com/fallow-rs/fallow/issues/6080))
