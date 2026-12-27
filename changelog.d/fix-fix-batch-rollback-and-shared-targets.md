### Fixed

- **`fallow fix` rolls back written files when a rename fails mid-batch.** When validation or a rename fails, `fallow fix` stops at once. It restores earlier files whose bytes still match the written result, and it deletes files created in the same batch. If any restore fails or a written file changed externally, `fallow fix` keeps the fix journal for recovery.
- **`fallow fix` refuses batches with source symlinks or duplicate canonical targets.** When a fix batch contains a non-config symbolic link or two entries for one canonical file, `fallow fix` refuses the batch with exit code 2. Symlinked configuration files still write through to their target.
