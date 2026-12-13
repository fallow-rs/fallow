### Fixed

- **A coverage map that misses an export no longer raises its CRAP score.** When the coverage map did not match an export that a test imports, fallow scored it with the 40% estimate for other code in a tested file. A run without the map uses the 85% estimate. A function that the map does not match now gets the same score as in a run without the map, so a partial or stale map adds no false CRAP findings.
- **`--production` health runs score a module with many exports faster.** Fallow now finds the test-imported exports of a module in one pass.
