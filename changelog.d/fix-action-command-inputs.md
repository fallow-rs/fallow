### Changed

- **The GitHub Action rejects health and coverage inputs that the command does not use.** `score`, `trend` and `save-snapshot` need `command: health`. `coverage` and `coverage-root` need `command: health` or `command: audit`. The Action ignored these inputs for an explicit command such as `dead-code`, so a step without a score or a snapshot looked correct. The step now exits 2 before the analysis and names the correct command. The GitLab template has the same rule. (Closes [#7199](https://github.com/fallow-rs/fallow/issues/7199))
