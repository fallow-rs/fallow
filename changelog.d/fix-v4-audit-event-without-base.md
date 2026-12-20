### Fixed

- **The GitHub Action and the GitLab template say when an audit checked nothing.** An event such as `push`, `schedule` or `workflow_dispatch` has no base commit, so `fallow audit` compares `HEAD` with itself. The job still passes, and it now shows a warning with the remedy. Before, the audit counted `fallow-results.json` and `fallow-stderr.log` as changed files, and the warning did not appear unless Git ignored these files. Run the audit on pull or merge requests, or set `changed-since` (`FALLOW_CHANGED_SINCE`).
