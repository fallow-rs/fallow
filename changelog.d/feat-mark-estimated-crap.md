### Changed

- **Each CRAP score from estimated coverage now says so.** Without a coverage file, fallow estimates the coverage of a function from static test reachability. A finding over the CRAP limit from that estimate looked the same as a finding from measured coverage.
  The human CRAP row of `fallow health` and `fallow audit` now ends with `(estimated coverage)`. The SARIF message of a CRAP finding ends with `estimated coverage`. In JSON, the note of the `add-tests` or `increase-coverage` action says that the score is an estimate and names `--coverage`. The `coverage_source` field does not change, so a consumer can filter on it.
  The human `fallow audit` output gives the number of CRAP findings that use estimated coverage below the status line.
  The severity of a finding does not change. Under `audit --gate new-only`, a finding that exceeds only the CRAP limit with estimated coverage already has `effective_severity: warn`. (Closes [#5248](https://github.com/fallow-rs/fallow/issues/5248))
