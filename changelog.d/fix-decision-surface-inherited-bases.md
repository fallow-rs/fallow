### Fixed

- **The decision surface of the API and the MCP server no longer shows boundary edges, cycles and public exports of the default branch as decisions of the change.** A branch can track its own upstream and merge the default branch. On such a branch, `run_decision_surface` now compares these keys against each inherited base, as `fallow audit` does. A boundary edge, a cycle or a public export that the default branch added is not new. A public export that the default branch removed is not a removal of the change. A renamed file in an old cycle also no longer shows as a new cycle. Dependency decisions still compare against the primary base only, as in `fallow audit`.
  (Closes [#6080](https://github.com/fallow-rs/fallow/issues/6080))
