### Fixed

- **A snapshot write that fails keeps the old snapshot.** With `fallow health --save-snapshot` on a full disk, Fallow emptied the snapshot at the path before it exited 2, so the trend lost its data. Fallow now replaces the file only after it wrote the full content. The same applies to the file of `fallow viz --out`. The rewrite of a baseline and of a `--json-file` now also stops when the final sync to disk fails, keeps the permission bits under each umask, and refuses a file that the user cannot write.
