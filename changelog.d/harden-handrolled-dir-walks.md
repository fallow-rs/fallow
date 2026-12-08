### Fixed

- **Audit cache sizing no longer exhausts file descriptors on wide `node_modules` trees.** `directory_size_bytes` now bounds open descriptors by tree depth on Unix (with `openat` and `statat`) and by one open handle at a time on non-Unix, instead of opening every sibling directory simultaneously.

### Security

- **Guarded file reads and source-map walks now pin intermediate directories against symlink swaps.** Shared `open_file_inside_resolved` walks each directory component with `openat` (`O_NOFOLLOW`, using search-only flags where supported) on Unix and verifies the normalized handle path on Windows, and parallel cache worktree removal uses `openat` and `unlinkat` on Unix.

### Performance

- **Workspace and source-map directory scans avoid redundant `stat` and `canonicalize` calls.** Workspace scans check skip-listed names and `DirEntry::file_type` before falling back to `is_dir`, and source-map collection reuses the verified parent directory path for regular files.
