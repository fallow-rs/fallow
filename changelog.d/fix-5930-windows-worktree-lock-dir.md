### Fixed

- **Reject non-file worktree lock paths in `fallow audit`.** Before this fix, `fallow audit` treated any access-denied error on `<git-common-dir>/fallow-worktrees.lock` as a shared-repository lock file. When the lock path was a directory on Windows or an unreadable FIFO on Unix, `fallow audit` continued without the lock. Now Fallow checks the metadata of the lock path and does not follow links. It continues without the lock only when both checks confirm the same regular file, and it rejects all other entries. On Windows, Fallow does not follow symlinks or junctions when it opens the lock file, and it keeps cloud-sync placeholder files valid.
  (Closes [#5930](https://github.com/fallow-rs/fallow/issues/5930))
  Thanks [@GGGODLIN](https://github.com/GGGODLIN) for the patch in [#5947](https://github.com/fallow-rs/fallow/pull/5947).
