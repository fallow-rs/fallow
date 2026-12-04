### Fixed

- **The GitHub Action and the GitLab template count a baseline from the `baselines` config section.**
  Before, `fail-on-stale-baseline` (and `FALLOW_FAIL_ON_STALE_BASELINE`) stopped the job with exit 2 when only the config named the baseline.
  Now the checks before the run read the section with `fallow config`. The checks after the run read `baseline_staleness` from the output.
  On a pull request, a dead-code baseline from the config now turns off the auto changed-since scope when the config file changes, as the `baseline` input does.
  The combined run judges the `health` and `dupes` keys of the section, and re-reads them over the whole project on a scoped run.
  The `baseline-path` output names the config path when the config gives the baseline.
  When `fallow config` fails, the gate without a baseline input exits 2 and names the cause. An older fallow that rejects the `baselines` key fails this way.
  A config path with an ASCII control character fails the job with exit 2, as a baseline input does.
  (Closes [#5726](https://github.com/fallow-rs/fallow/issues/5726))
