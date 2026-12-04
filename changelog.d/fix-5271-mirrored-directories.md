### Fixed

- **`fallow dupes` reports a mirrored directory pair only when the same-named files are mostly copies.**
  Before, 3 same-named files that shared one small clone each made a pair, also when the files had only a few duplicated lines.
  Now a file counts only when duplicated code covers at least 80% of its code lines in both directories, and a pair needs 3 such files.
  Blank lines, comment-only lines and import lines are not code lines.
  `shared_files` and `total_lines` list only these files.
  The human output now shows the same pairs as the JSON output, and `--top` no longer changes the pairs.
  `fallow explain mirrored-directory` describes the check.
  (Closes [#5271](https://github.com/fallow-rs/fallow/issues/5271))
