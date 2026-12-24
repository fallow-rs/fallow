### Fixed

- **Fallow reads only regular files of a project.** It treats another kind of
  entry as an unreadable file, and gives a warning when the entry has a source
  extension. A path that you give in a flag can still be a pipe, for example
  `--diff-file <(git diff)`.
  The resolver now ignores a manifest over 16 MB, so the first run after the
  update builds the graph cache again.
