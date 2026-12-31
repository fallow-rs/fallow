### Added

- **`audit.addedDependencyScope: "repository"` limits `added-dependency` to external packages that are new to the project.**
  By default, the rule compares each `package.json` only with its own earlier version.
  A new workspace then gives a finding for each tool that other workspaces already use.
  With `repository`, `fallow audit` skips workspace dependencies, and packages that the root manifest or a workspace manifest installed at the audit base.
  An alias such as `"x": "npm:y@1"` counts as `y`.
  A transitive package that is only in the lockfile is new when a manifest first declares it.
  When two workspaces add the same new package, each manifest gets a finding.
  The default value `manifest` keeps the current behavior.
  (Closes [#8034](https://github.com/fallow-rs/fallow/issues/8034))
