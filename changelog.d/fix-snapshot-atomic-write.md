### Fixed

- **A failed `fallow health --save-snapshot` keeps the old snapshot.** On a full disk, the run emptied the snapshot at the path before it exited 2, so the trend lost its data. Fallow now replaces the file only after it wrote the full content. The same applies to the file of `fallow viz --out`.
