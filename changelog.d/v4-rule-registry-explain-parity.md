### Fixed

- `fallow schema rules` and the npm rule registry list every rule known to
  `fallow explain`, including feature flags, runtime coverage and mutation
  findings. Check `configurable` before setting a rule severity in `rules`.
- `fallow report --from` uses the live SARIF and CodeClimate IDs for
  combined complexity and absent optional props in saved reports.
- CodeClimate uses `fallow/flag-retirement-candidate` for retirement findings,
  matching SARIF. Update filters that check for `fallow/flag-retirement`.
