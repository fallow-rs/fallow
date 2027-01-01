### Fixed

- **`fallow audit` works with Git older than 2.31.** On Git 2.30, the version
  in Debian 11, an audit from a subdirectory failed with exit code 2. An audit
  during a merge could report findings of the base branch as introduced. Both
  work now.
  (Closes [#8201](https://github.com/fallow-rs/fallow/issues/8201))
