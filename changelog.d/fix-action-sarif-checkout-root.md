### Fixed

- **The GitHub Action ignores inherited Git variables when it finds the
  checkout root for SARIF paths.** `GIT_DIR` and `GIT_WORK_TREE` of an
  enclosing repository no longer add the checkout folder to each path.
