### Fixed

- **Parallel `fallow audit` runs on one repository no longer fail on the base snapshot.** Git reads every entry under `.git/worktrees` without a lock. When two audits of one repository registered or removed a base snapshot at the same time, from the main checkout or a linked worktree, `git worktree add` failed. The audit then stopped with "could not create a temporary worktree" and exit code 2. Now Fallow holds a lock on `<git-common-dir>/fallow-worktrees.lock` while it changes `.git/worktrees`. In a repository that several users share, a user who cannot write the lock file still runs the audit. Thanks [@GGGODLIN](https://github.com/GGGODLIN) for the fix.
  (Closes [#5886](https://github.com/fallow-rs/fallow/issues/5886))
