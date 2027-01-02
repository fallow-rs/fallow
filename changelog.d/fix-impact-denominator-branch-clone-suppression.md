### Fixed

- **`fallow project impact` no longer counts a finding as resolved when the run did not look for it.** An audit with `--staged`, `--production`, `--workspace`, `--changed-workspaces`, a path, a diff filter or a baseline still records its verdict and its gate. It no longer credits findings that it left out. A branch switch in one checkout starts a new comparison, so the findings and failed gates of the other branch earn no credit.
- **`fallow project impact` credits a removed clone group as resolved when its file already had a duplication suppression.** Before, any `code-duplication` or blanket suppression in the file marked the group as intentional. Now only a suppression that is new in the run does.
- **The Impact store has schema version 4001.** Fallow keeps the history of a version 4000 store and upgrades it at the next record. An older Fallow 4 cannot write the store after that.
