### Fixed

- **Fallow refuses `--ci`, `--fail-on-findings`, `--fail-on-stale-baseline` and `--fail-on-parse-error` on commands that do not read them.** Commands without the gate now exit with code 2 instead of accepting the flag and letting the run pass. `fallow report --ci` and `fallow audit --decisions` keep their existing support.
