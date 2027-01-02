### Changed

- **The GitHub Action uses the default of 50 for `max-annotations: 0` and `max-comments: 0`.** The documentation already lists these inputs as positive integers. In earlier versions, `max-annotations: 0` stopped the annotation step on macOS runners and showed no annotations on Linux runners. To disable annotations, set `annotations: false`.
- **The GitHub Action posts with `github-token` when `branded-token` is not `auto`, `true`, or `false`, or when `broker-url` is not an HTTPS URL.** An unknown `branded-token` value previously acted like `auto`.

### Fixed

- **The GitHub Action uses the workspace for its report files when `artifacts-dir` is empty.** The annotation and job summary steps previously looked in the file system root for two report files.
- **The GitHub Action includes changed files moved into `root` and Git-quoted paths in GitHub API pull request diffs.** Earlier versions dropped these paths from the diff.
- **The GitHub Action detects a changed Fallow config in the GitHub API file list.** When you run Fallow 4.0.0 or 4.0.1 with a dead-code baseline, the Action now detects the config change.
- **The input check no longer expands wildcards in `mutation-scope`.** Previously, a matching file name that starts with `-` could stop the mutation run.
- **`ctx.fs.readJson()` in a code config rejects unclosed block comments and replaces block comments with a space.** Earlier versions parsed `[1/* x */2]` as `[12]`.

### Security

- **The GitHub Action runs the installed `fallow` binary only after its signature check passes.** Previously, the change scope step ran `fallow config show` even after a failed signature check.
- **The GitHub Action escapes workflow commands in inputs, report values, and render errors.** Those values can no longer start a workflow command.
- **The GitHub Action no longer passes OIDC tokens in `curl` or `jq` arguments.** Other processes on the runner can read process arguments. The Action also sends token requests only to HTTPS URLs.
- **The artifact checks in the GitHub Action and GitLab template reject backslashes, Windows drive paths, and control characters.**
- **The commands in `fallow viz` quote each file path for the shell.** Previously, a file name such as `$(command).ts` could run a command when you pasted the security or duplication command.
