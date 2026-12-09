### Fixed

- **`fallow audit` now detects renames that span a commit and the git index.** `try_get_renamed_files` now runs a single rename-detecting diff from the merge base against the index (`git diff --cached --find-renames <merge-base>`), so a file deleted in a commit and re-added with the same content in the index is recognized as renamed rather than deleted and new.
  (Closes [#6042](https://github.com/fallow-rs/fallow/issues/6042))
