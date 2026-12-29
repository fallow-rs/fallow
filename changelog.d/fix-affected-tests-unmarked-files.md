### Fixed

- **`fallow project info --affected-tests` now lists tests without a file name marker.**
  Fallow recognizes test calls in files that Vitest, Jest, Mocha or AVA select.
  A change to a module that only these tests import no longer forces a full run.
