### Fixed

- **The Node type `GuardReport` declares all four severities.** TypeScript
  rejected a read of `severities.boundary_coverage` and
  `severities.boundary_call_violation`, although each `guard()` report has them.
  The type now comes from the same generated contract as the other Node reports.
  (Closes [#7443](https://github.com/fallow-rs/fallow/issues/7443))
