### Breaking

- **Node accepts `only` or `skip` in `DeadCodeOptions`.** Replace boolean filters
  with selector names, for example `only: ["unused-files", "unused-deps"]`.
  Rust callers set `selection` to `Selection::Only(set)` or
  `Selection::AllExcept(set)` with a `SelectorSet`.

### Changed

- **The parse and duplication caches use the rule table for suppressions.**
  Fallow rebuilds both caches on the first run after the upgrade.
