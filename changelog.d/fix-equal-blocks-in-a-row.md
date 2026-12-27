### Fixed

- **`fallow duplication` reports two consecutive equal blocks when a similar block follows.**
  For example, an array can contain two identical objects and a third object with the same first key.
  Fallow now reports the two complete objects as one clone group.
