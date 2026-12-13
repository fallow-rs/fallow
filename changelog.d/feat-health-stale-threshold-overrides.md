### Added

- **`fallow health --fail-on-stale-threshold-override` fails the run on an out-of-date `thresholdOverrides` entry.** The gate is opt-in. A bare flag, `--fail-on-stale-threshold-override=no-match` or `health.failOnStaleThresholdOverride: true` fails the run when an entry matches no analyzed file or function. The level `stale` also fails the run when the ceilings of an entry for one threshold dimension change no result on every unit that the entry matches. The new `gate_outcomes["stale-threshold-override"]` entry gives the number of failing entries in `observed`, and stderr names each entry with its files, functions, reason and the config change that fixes it. An entry for a file with parse errors is not judged. A run that analyzes part of the project (`--changed-since`, `--workspace`, a diff, or production mode) skips the gate. `--no-fail-on-stale-threshold-override` turns off the config key for one run. The GitHub Action and the GitLab template fail the job on an enforced failure. ([#6347](https://github.com/fallow-rs/fallow/issues/6347))

### Fixed

- **A `maxCrap`-only `thresholdOverrides` entry no longer reads `no_match` when the run computes no CRAP score.** With `maxCrap: 0`, the CRAP dimension of an entry is not checked, so Fallow no longer reports such an entry as an entry that matches no file.
