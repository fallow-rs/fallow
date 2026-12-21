### Fixed

- **Scope `fallow similar-code` with `--diff-stdin` and `--diff-file -`.** `similar-code` now uses the cached CLI stdin diff index during discovery and intersects it with `--changed-since`. Empty stdin diffs produce an active empty scope matching an empty `--diff-file`.
- **Validate explicit `--file` paths in `fallow similar-code`.** `similar-code` now rejects missing paths and directories with exit code 2 and a structured JSON error under `--format json`.
- **Honor `--quiet` in `fallow similar-code setup`.** `setup --local --yes --quiet` now suppresses download progress lines on stderr in human mode while preserving confirmation prompts, final results, and errors.
- **Remove duplicate exit-status wording in similar-code provider errors.** Companion process failures now format exit codes and signals once instead of repeating `status exit status:`.
