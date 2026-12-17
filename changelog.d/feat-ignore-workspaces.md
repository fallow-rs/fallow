### Added

- **Exclude whole workspaces from discovery and the module graph with `ignoreWorkspaces`.** Set `ignoreWorkspaces` to workspace package names or project-root-relative directory globs (for example `["services/*", "infra/cdk"]`) to omit matching workspaces before fallow walks or parses their files. Prefix an entry with `!` to keep a workspace matched by an earlier wildcard. `fallow migrate` now migrates `ignoreWorkspaces` entries automatically. Thanks [@viclafouch](https://github.com/viclafouch) for the report. (Closes [#6548](https://github.com/fallow-rs/fallow/issues/6548))
