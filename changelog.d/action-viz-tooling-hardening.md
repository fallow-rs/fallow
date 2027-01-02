### Changed

- **The GitHub Action uses the default of 50 for `max-annotations: 0` and `max-comments: 0`.** The Action already documented these inputs as positive integers. Before, `max-annotations: 0` stopped the annotation step on macOS runners and showed no annotations on Linux runners. To get no annotations, set `annotations: false`.
- **The GitHub Action posts with `github-token` when `branded-token` is not `auto`, `true` or `false`, or when `broker-url` is not an HTTPS URL.** Before, an unknown `branded-token` value had the same effect as `auto`.

### Fixed

- **The GitHub Action keeps its report files in the workspace when `artifacts-dir` is empty.** Before, the annotation step and the job summary step used the file system root for two files.
- **The GitHub Action keeps a file that a pull request moves into `root`, and a path that Git puts in quotes.** This applies when the Action gets the pull request diff from the GitHub API. Before, the Action dropped these files from the diff.
- **The GitHub Action finds a changed Fallow config in the file list of the GitHub API.** This applies to a run with Fallow 4.0.0 or 4.0.1 and a dead-code baseline.
- **A path in `mutation-scope` with a wildcard no longer expands to file names during the input check.** Before, a file name that starts with `-` could stop the mutation run.
- **`ctx.fs.readJson()` in a code config rejects a JSONC file with an open block comment, and reads a comment between two values as a space.** Before, `[1/* x */2]` became `[12]`.

### Security

- **The GitHub Action starts the installed `fallow` only after its signature check passes.** Before, the change scope step ran `fallow config show` also after a failed check.
- **The GitHub Action escapes workflow commands in more messages.** An input value, a report value or the error output of a failed render can no longer start a workflow command.
- **The GitHub Action no longer puts the OIDC request token in the arguments of `curl`.** Other processes on the runner can read these arguments. The Action sends its token requests only to HTTPS URLs.
- **The artifact checks of the GitHub Action and the GitLab template refuse backslashes, Windows drive paths and control characters.**
- **The commands that `fallow viz` shows quote each file path for the shell.** Before, a file name such as `$(command).ts` could run a command when you pasted the security command or the duplication command.
