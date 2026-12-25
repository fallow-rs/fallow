### Fixed

- **Saved v4 baselines stay valid when a newer release adds a threshold key.** `BaselineSettings::check` now fills missing threshold keys in a saved baseline from the default values for that analysis mode, while still rejecting baselines whose recorded values differ from the current run. Closes #7463.
- **`fallow watch` now applies a configured dead-code baseline (`baselines.deadCode`) and `--baseline` / `--no-baseline`.** Watch also monitors the active baseline file so edits to it trigger a re-analysis. Closes #7463.
