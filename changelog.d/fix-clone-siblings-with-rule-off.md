### Fixed

- **Bare `fallow` keeps the clone siblings of a health target when
  `code-duplication` is `off`.** With the rule or an override set to `off`,
  the report left out `evidence.clone_siblings` of the refactoring targets.
  `fallow health --targets` showed them. Both commands now show them. The
  rule still removes the clone findings from the duplication section.
