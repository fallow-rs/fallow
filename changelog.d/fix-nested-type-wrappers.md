### Fixed

- **Nested type arguments need less work.** Fallow now stores each level of a
  nested type such as `Array<Array<string>>` once. The findings do not change.
