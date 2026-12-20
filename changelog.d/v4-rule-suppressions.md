### Breaking

- **Use report codes in suppression comments.** Each unknown token produces a
  `stale-suppression` finding with a suggested code. Valid targets in the same
  comment still apply. Use `boundary-call-violation` for calls and
  `boundary-coverage` for files outside all zones.
  Fallow rebuilds the extraction cache so that a saved alias cannot hide a finding.
