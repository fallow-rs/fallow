### Fixed

- **Repeated GitHub Action audit steps no longer count earlier Action output artifacts as changed files.** The Action records the exact artifact paths it writes in a per-job manifest, and `fallow` excludes only those allowlisted regular files from untracked changed-file discovery. Repeated zero-diff audits keep `changed_files_count: 0` with the empty-diff warning, distinct `artifacts-dir` steps keep the true changed-file count without moving or deleting earlier outputs, and untracked user files and tracked edits stay counted.
