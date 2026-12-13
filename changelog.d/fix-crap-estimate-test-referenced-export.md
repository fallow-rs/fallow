### Fixed

- **A coverage map no longer raises the CRAP score of an export that a test imports.** When the coverage map did not match such a function, fallow scored it with the 40% estimate for other code in a tested file. A run without the map uses the 85% estimate. The score with and without the map is now the same, so a partial or stale map adds no false CRAP findings.
