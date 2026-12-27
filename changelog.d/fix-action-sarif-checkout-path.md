### Fixed

- **The GitHub Action uses the repository root for SARIF paths.** When
  `actions/checkout` uses `path`, the Action omits the checkout folder from
  each path. It keeps the package folder for a nested `root`.
